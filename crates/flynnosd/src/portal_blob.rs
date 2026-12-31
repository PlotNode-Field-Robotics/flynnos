//! Attached files for the Portal (stage 8): the daemon's half of
//! `GET /api/v1/blob/<sha256 hex>`.
//!
//! [`StoreBlob`] answers "may this hash be served, and from which file?".
//! The rule is [`visible_blob`](crate::portal_item::visible_blob): the blob is
//! recorded and some live attachment to it sits on an item the item page may
//! show. A hash that nobody stored, one attached to nothing, and one attached
//! only to voided items or people records are all the same `NotFound`, and so
//! is a forgotten one, even while its bytes are still on disk.
//!
//! The bytes are read from the blob store's own files
//! (`<data>/blobs/blobs/sha256/ab/<hex>`) by path, without taking the store's
//! lock (the service already holds it for uploads). The file is opened with
//! `O_NOFOLLOW` (a link is refused at the open, not checked beforehand), then
//! `fstat`ed on the open descriptor: it must be a plain file whose length is
//! the size the ledger recorded for the blob. Anything else is `NotFound`. The
//! route streams the open file in chunks, so nothing here reads a file whole.
//!
//! A file on no item has its own door, [`BlobSource::unattached`] (FT-1554):
//! a download only, and never one a hidden kind once used.
//!
//! Size variants (`?w=400|1200`, Codex C1, FT-1028) go through the same
//! visibility rule and the same open, then the viewer's jailed worker and its
//! cache ([`flynnos_preview::pages::render_page`]). Only a picture the browser
//! may show inline (PNG, JPEG, GIF, WebP, no markup name) has variants; no
//! decoder ever runs in this process.

use crate::portal_item::{VisibleBlob, visible_blob};
use flynnos_blobs::{BlobId, BlobStore};
use flynnos_items::model::View;
use flynnos_items::store::ItemReader;
use flynnos_portal_api::{
    BlobAnswer, BlobFile, BlobSource, PageAnswer, VariantAnswer, served_type,
};
use flynnos_preview::pages::{PageError, PageImage, PageRequest, render_page};
use flynnos_preview::viewer::Viewer;
use flynnos_tron::interim::forget::unattached;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The blob source over the item store's read model and the blob store's files.
pub struct StoreBlob<S: disc::Store>
where
    S::Error: std::fmt::Debug,
{
    reader: ItemReader<S>,
    /// The blob store's root (`<data>/blobs`).
    root: PathBuf,
    /// The preview viewer that makes size variants (`None`: there are none).
    viewer: Option<Arc<Viewer>>,
}

impl<S: disc::Store> StoreBlob<S>
where
    S::Error: std::fmt::Debug,
{
    pub fn new(reader: ItemReader<S>, root: PathBuf) -> Self {
        StoreBlob {
            reader,
            root,
            viewer: None,
        }
    }

    /// Make size variants with this viewer (the jailed worker and its cache).
    pub fn with_viewer(mut self, viewer: Option<Arc<Viewer>>) -> Self {
        self.viewer = viewer;
        self
    }
}

impl<S: disc::Store + Send + Sync + 'static> BlobSource for StoreBlob<S>
where
    S::Error: std::fmt::Debug,
{
    fn blob(&self, hex: &str) -> BlobAnswer {
        let Some(vis) = self.reader.read(|v, _| visible_blob(v, hex)) else {
            return BlobAnswer::NotFound;
        };
        open_visible(&self.root, hex, vis)
    }

    fn unattached(&self, hex: &str) -> BlobAnswer {
        let Some(vis) = self.reader.read(|v, _| unattached_download(v, hex)) else {
            return BlobAnswer::NotFound;
        };
        open_visible(&self.root, hex, vis)
    }

    fn unattached_page(&self, hex: &str, page: u32, width: u32) -> PageAnswer {
        match self.render(hex, page, width, unattached_download, is_pdf) {
            Drawn::Page(p) => PageAnswer::Png {
                png: p.png,
                pages: p.pages,
            },
            Drawn::NotFound => PageAnswer::NotFound,
            Drawn::Unavailable => PageAnswer::Unavailable,
        }
    }

    fn variant(&self, hex: &str, width: u32) -> VariantAnswer {
        match self.render(hex, 1, width, visible_blob, has_variants) {
            Drawn::Page(page) => VariantAnswer::Png(page.png),
            Drawn::NotFound => VariantAnswer::NotFound,
            Drawn::Unavailable => VariantAnswer::Unavailable,
        }
    }

    fn page(&self, hex: &str, page: u32, width: u32) -> PageAnswer {
        match self.render(hex, page, width, visible_blob, is_pdf) {
            Drawn::Page(p) => PageAnswer::Png {
                png: p.png,
                pages: p.pages,
            },
            Drawn::NotFound => PageAnswer::NotFound,
            Drawn::Unavailable => PageAnswer::Unavailable,
        }
    }
}

/// What the worker drew, or why not.
enum Drawn {
    Page(PageImage),
    NotFound,
    Unavailable,
}

impl<S: disc::Store + Send + Sync + 'static> StoreBlob<S>
where
    S::Error: std::fmt::Debug,
{
    /// Page `page` of a blob that `find` may serve and that passes `may`,
    /// drawn `width` wide by the jailed preview worker (through its cache).
    fn render(
        &self,
        hex: &str,
        page: u32,
        width: u32,
        find: fn(&View, &str) -> Option<VisibleBlob>,
        may: fn(&VisibleBlob) -> bool,
    ) -> Drawn {
        let Some(vis) = self.reader.read(|v, _| find(v, hex)) else {
            return Drawn::NotFound;
        };
        if vis.forgotten.is_some() || !may(&vis) {
            return Drawn::NotFound;
        }
        let Some(viewer) = self.viewer.as_deref() else {
            return Drawn::Unavailable;
        };
        let Ok(id) = format!("sha256:{hex}").parse::<BlobId>() else {
            return Drawn::NotFound;
        };
        let Ok(req) = PageRequest::new(page, width) else {
            return Drawn::NotFound;
        };
        let mime = vis.mime.clone();
        // the same checked open as a download: no link, a plain file, the recorded size
        let root = self.root.clone();
        let hex = hex.to_string();
        let open = move || match open_visible(&root, &hex, vis.clone()) {
            BlobAnswer::Found(f) => Ok(f.file),
            BlobAnswer::NotFound => Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "blob file missing or changed",
            )),
        };
        match render_page(
            viewer,
            &open,
            &id,
            &mime,
            req,
            flynnos_blobs::Origin::Outside,
        ) {
            Ok(page) => Drawn::Page(page),
            // the file itself cannot be drawn, or the page is past the end:
            // asking again will not help
            Err(PageError::Refused(_) | PageError::NotPaged(_) | PageError::OutOfRange(_)) => {
                Drawn::NotFound
            }
            Err(PageError::BadRequest(_) | PageError::Unavailable(_)) => Drawn::Unavailable,
        }
    }
}

/// Only a PDF (by the type sniffed at upload) has pages to show. Drawing a
/// page makes a PNG, so the file's own name does not matter here.
fn is_pdf(vis: &VisibleBlob) -> bool {
    vis.mime == "application/pdf"
}

/// Only a picture the browser may show inline (PNG, JPEG, GIF, WebP, no
/// markup name) has size variants.
fn has_variants(vis: &VisibleBlob) -> bool {
    let (ctype, inline) = served_type(&vis.mime);
    inline && vis.show && ctype.starts_with("image/")
}

/// A file on no item that no hidden kind ever used: a download only.
fn unattached_download(v: &View, hex: &str) -> Option<VisibleBlob> {
    let f = unattached(v, usize::MAX)
        .files
        .into_iter()
        .find(|f| f.hash == hex && !f.private)?;
    Some(VisibleBlob {
        mime: f.mime,
        size: f.size,
        filename: f.names.into_iter().next().unwrap_or_else(|| "file".into()),
        show: false,
        forgotten: None,
    })
}

/// Open the stored file for a blob the ledger says may be served.
fn open_visible(root: &Path, hex: &str, vis: VisibleBlob) -> BlobAnswer {
    if vis.forgotten.is_some() {
        return BlobAnswer::NotFound;
    }
    let Ok(id) = format!("sha256:{hex}").parse::<BlobId>() else {
        return BlobAnswer::NotFound;
    };
    let path = BlobStore::path_in(root, &id);
    // O_NOFOLLOW at the open, then look at the open descriptor, never the path
    let Ok(file) = flynnos_mcp::blobs::open_nofollow(&path) else {
        return BlobAnswer::NotFound;
    };
    let Ok(meta) = file.metadata() else {
        return BlobAnswer::NotFound;
    };
    if !meta.is_file() || meta.len() != vis.size {
        return BlobAnswer::NotFound;
    }
    BlobAnswer::Found(BlobFile {
        file,
        size: meta.len(),
        media_type: vis.mime,
        filename: vis.filename,
        show: vis.show,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use disc_store_file::MemStore;
    use flynnos_items::TestSchema;
    use flynnos_items::store::{CounterRng, ManualClock};
    use flynnos_tron::{Plugins, Principal, Tron, TronConfig};
    use serde_json::json;
    use std::sync::Arc;

    fn tron() -> Tron<MemStore> {
        Tron::boot(
            MemStore::new(),
            Plugins::schema_only(Arc::new(TestSchema::default().with_capture())),
            TronConfig::default(),
            Arc::new(ManualClock::new(10_000_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap()
    }

    /// With the capture-only schema there is no blob namespace, so a store
    /// with nothing recorded must answer every well formed hash the same way.
    #[test]
    fn a_hash_nobody_stored_is_not_found() {
        let t = tron();
        t.apply_inline(
            &Principal::mcp("desk-a", "desk-a-s1"),
            &json!([{"op": "capture", "title": "a note"}]),
            "key-blob-0001",
        )
        .unwrap();
        let dir = std::env::temp_dir().join(format!("pblob-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let hex = "ab".repeat(32);
        // even with a file on disk under that hash, an unrecorded blob is not served
        let p = BlobStore::path_in(&dir, &format!("sha256:{hex}").parse::<BlobId>().unwrap());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"synthetic").unwrap();
        let src = StoreBlob::new(t.reader(), dir.clone());
        assert!(matches!(src.blob(&hex), BlobAnswer::NotFound));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pblob-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn vis(size: u64) -> VisibleBlob {
        VisibleBlob {
            mime: "text/plain".into(),
            size,
            filename: "note.txt".into(),
            show: true,
            forgotten: None,
        }
    }

    fn place(root: &Path, hex: &str) -> PathBuf {
        let p = BlobStore::path_in(root, &format!("sha256:{hex}").parse::<BlobId>().unwrap());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        p
    }

    #[test]
    fn a_forgotten_file_is_not_served_even_while_its_bytes_are_there() {
        let root = scratch("forgot");
        let hex = "cd".repeat(32);
        std::fs::write(place(&root, &hex), b"synthetic").unwrap();
        assert!(matches!(
            open_visible(&root, &hex, vis(9)),
            BlobAnswer::Found(_)
        ));
        let mut gone = vis(9);
        gone.forgotten = Some(7_000);
        assert!(matches!(
            open_visible(&root, &hex, gone),
            BlobAnswer::NotFound
        ));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_pictures_shown_inline_have_variants() {
        let v = |mime: &str, show: bool| VisibleBlob {
            mime: mime.into(),
            size: 1,
            filename: "x".into(),
            show,
            forgotten: None,
        };
        for m in ["image/png", "image/jpeg", "image/gif", "image/webp"] {
            assert!(has_variants(&v(m, true)), "{m}");
            // a picture also attached under a markup name is never drawn
            assert!(!has_variants(&v(m, false)), "{m}");
        }
        for m in [
            "application/pdf",
            "image/svg+xml",
            "text/plain",
            "image/heic",
            "",
        ] {
            assert!(!has_variants(&v(m, true)), "{m}");
        }
    }

    #[test]
    fn only_a_pdf_has_pages() {
        let v = |mime: &str, name: &str| VisibleBlob {
            mime: mime.into(),
            size: 1,
            filename: name.into(),
            show: !name.ends_with(".html"),
            forgotten: None,
        };
        assert!(is_pdf(&v("application/pdf", "manual.pdf")));
        // drawn as a PNG, so a markup name does not matter
        assert!(is_pdf(&v("application/pdf", "manual.html")));
        for m in ["image/png", "text/plain", "application/x-pdf", ""] {
            assert!(!is_pdf(&v(m, "x.pdf")), "{m}");
        }
    }

    #[test]
    fn an_unknown_hash_has_no_page() {
        let t = tron();
        let dir = scratch("nopage");
        let src = StoreBlob::new(t.reader(), dir.clone());
        assert!(matches!(
            src.page(&"ab".repeat(32), 1, 400),
            PageAnswer::NotFound
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_unknown_hash_has_no_variant() {
        let t = tron();
        let dir = scratch("noviewer");
        let src = StoreBlob::new(t.reader(), dir.clone());
        // no viewer here: an unknown hash is still the same 404, never 503
        assert!(matches!(
            src.variant(&"ab".repeat(32), 400),
            VariantAnswer::NotFound
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_plain_file_of_the_recorded_size_is_opened() {
        let root = scratch("ok");
        let hex = "cd".repeat(32);
        std::fs::write(place(&root, &hex), b"synthetic").unwrap();
        let BlobAnswer::Found(f) = open_visible(&root, &hex, vis(9)) else {
            panic!("not found")
        };
        assert_eq!((f.size, f.show, f.filename.as_str()), (9, true, "note.txt"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_size_that_differs_from_the_ledger_is_refused() {
        let root = scratch("size");
        let hex = "ef".repeat(32);
        std::fs::write(place(&root, &hex), b"synthetic").unwrap();
        for recorded in [0, 8, 10, 1 << 20] {
            assert!(
                matches!(
                    open_visible(&root, &hex, vis(recorded)),
                    BlobAnswer::NotFound
                ),
                "{recorded}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_place_of_the_blob_file_is_refused() {
        let root = scratch("link");
        let outside = scratch("link-outside");
        std::fs::write(outside.join("secret.txt"), b"synthetic").unwrap();
        let hex = "12".repeat(32);
        // same length as the record, so only the link itself can be the reason
        std::os::unix::fs::symlink(outside.join("secret.txt"), place(&root, &hex)).unwrap();
        assert!(matches!(
            open_visible(&root, &hex, vis(9)),
            BlobAnswer::NotFound
        ));
        // a directory is refused too
        let hex2 = "34".repeat(32);
        std::fs::create_dir(place(&root, &hex2)).unwrap();
        assert!(matches!(
            open_visible(&root, &hex2, vis(0)),
            BlobAnswer::NotFound
        ));
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }
}
