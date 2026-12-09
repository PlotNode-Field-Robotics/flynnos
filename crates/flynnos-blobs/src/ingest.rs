//! The upload ingester (FT-287): one transport-free call that the Portal and
//! the Chrome extension both make with a `Read`.
//!
//! The bytes stream into a temp file while they are hashed (that is
//! `BlobStore::put`; memory use does not depend on the size), the size limit
//! is enforced while streaming (so a huge or endless body stops early and
//! leaves nothing behind), the type is sniffed from the real bytes (the
//! client's declared type and the file name are never used), and the blob is
//! attached to the content-addressed store. The same bytes uploaded twice give
//! the same blob id, stored once.

use std::io::{self, Read};

use crate::error::{Error, Result};
use crate::id::BlobId;
use crate::origin::Origin;
use crate::record::{Attachment, check_text, clean_filename};
use crate::sniff::sniff_media_type;
use crate::store::{AttachOptions, AttachmentStore};

/// Per-upload choices.
#[derive(Clone, Debug)]
pub struct IngestOptions {
    /// The length the client announced (a `Content-Length`), if any. A
    /// length over the limit is refused before a byte is read; the stream
    /// is still counted, so a client cannot lie its way past the limit.
    pub declared_len: Option<u64>,
    /// Where the content came from; the Portal sets `Outside` for files a
    /// person drops in, the extension `WebClip` for a clipped page.
    pub origin: Origin,
}

impl Default for IngestOptions {
    /// Uploaded bytes are outside data unless the caller says otherwise:
    /// `Own` must be asked for.
    fn default() -> Self {
        IngestOptions {
            declared_len: None,
            origin: Origin::Outside,
        }
    }
}

/// What an ingest learned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ingested {
    /// The blob ref (`sha256:<hex>`).
    pub blob: BlobId,
    /// Sniffed from the bytes.
    pub media_type: &'static str,
    pub size: u64,
    /// False when identical bytes were already stored (idempotent).
    pub newly_stored: bool,
    pub origin: Origin,
    /// The first bytes (up to 512), for the files-host policy.
    pub head: Vec<u8>,
}

/// The error a [`Capped`] reader raises past its limit.
#[derive(Debug)]
struct OverLimit(u64);

impl std::fmt::Display for OverLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "upload is over the {} byte limit", self.0)
    }
}

impl std::error::Error for OverLimit {}

/// Reads at most `max` bytes, then fails instead of stopping quietly (a body
/// that is cut at the limit must not be stored as if it were whole).
struct Capped<R> {
    inner: R,
    max: u64,
    seen: u64,
}

impl<R: Read> Read for Capped<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.seen = self.seen.saturating_add(n as u64);
        if self.seen > self.max {
            return Err(io::Error::other(OverLimit(self.max)));
        }
        Ok(n)
    }
}

/// The largest upload the ingester takes: the config's upload limit, never
/// more than the store's per-file limit.
pub fn upload_limit(store: &AttachmentStore) -> u64 {
    let c = store.config();
    c.max_upload_bytes.min(c.max_file_bytes)
}

/// Stream `src` into the store.
///
/// Errors: [`Error::FileTooLarge`] (declared or streamed size over the
/// limit), [`Error::StoreFull`], [`Error::Invalid`] for an empty body, I/O.
/// A refused upload leaves no blob and no temp file behind.
pub fn ingest(store: &AttachmentStore, src: impl Read, opts: &IngestOptions) -> Result<Ingested> {
    let limit = upload_limit(store);
    if opts.declared_len.is_some_and(|n| n > limit) {
        return Err(Error::FileTooLarge { limit });
    }
    let capped = Capped {
        inner: src,
        max: limit,
        seen: 0,
    };
    let put = store.put_blob(capped).map_err(|e| match e {
        Error::Io(io) if io.get_ref().is_some_and(|i| i.is::<OverLimit>()) => {
            Error::FileTooLarge { limit }
        }
        e => e,
    })?;
    if put.size == 0 {
        // the empty blob is harmless to keep (its GC marker expires), but an
        // empty upload is a mistake worth telling the caller about
        return Err(Error::Invalid("empty upload".into()));
    }
    Ok(Ingested {
        media_type: sniff_media_type(&put.head),
        blob: put.id,
        size: put.size,
        newly_stored: put.newly_stored,
        origin: opts.origin,
        head: put.head,
    })
}

/// [`ingest`], then attach the blob under `filename` (display only) so it
/// is referenced. The origin label goes on the record.
pub fn ingest_and_attach(
    store: &AttachmentStore,
    src: impl Read,
    filename: &str,
    caption: &str,
    added_by: &str,
    opts: &IngestOptions,
) -> Result<(Ingested, Attachment)> {
    // check the text first: a refusal after the store must not leave an
    // orphan blob that holds quota until GC
    clean_filename(filename)?;
    check_text(caption, added_by)?;
    let got = ingest(store, src, opts)?;
    let att = store.attach_existing(
        &got.blob,
        filename,
        caption,
        added_by,
        &AttachOptions {
            origin: opts.origin,
            ..AttachOptions::default()
        },
    )?;
    Ok((got, att))
}
