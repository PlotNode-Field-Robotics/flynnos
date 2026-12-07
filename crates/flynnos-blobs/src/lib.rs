//! The FlynnOS attachment store (design: docs/design/tickets.md section 4.4; spec: docs/design/tickets-spec.md section 6).
//!
//! Three layers, all synchronous and std-first:
//!
//! * [`BlobStore`]: content-addressed, write-once files on disk. The id is the
//!   SHA-256 of the bytes (`sha256:<hex>`, via `disc-sha256`). Writes stream
//!   into a temp file, are fsynced, renamed into a sharded directory and the
//!   directory is fsynced, so a crash leaves either the whole blob or nothing.
//!   Identical bytes are stored once.
//! * [`Attachment`] records: separate metadata (filename, media type sniffed
//!   from magic bytes, size, caption, who and when, blob hash) with a stable
//!   versioned binary encoding ([`Attachment::encode`]) that the ticket crate
//!   can later store in DISC. This crate does not depend on `flynnos-items`.
//! * [`AttachmentStore`]: blob store plus records, reference counting and
//!   grace-period garbage collection (default 30 days, injected [`Clock`], no
//!   deletions while the clock is below a sane floor, as on a CM4 with no RTC),
//!   size limits, and previews. Records are files here. On a FlynnOS box
//!   the ledger is the record (WP-8a): `upload` stores bytes with
//!   [`BlobStore`] and writes a `BlobRecorded` event, and an attachment is an
//!   `attachment` link (`flynnos-items`); this file-record layer remains for
//!   stand-alone use and as a migration source.
//!
//! # Previews
//!
//! Previews are made from the stored blob, never from the upload path.
//!
//! * Images (jpeg, png, webp, gif): a PNG thumbnail decoded under pixel and
//!   memory caps. Decoding and re-encoding drops all metadata, so thumbnails
//!   carry no EXIF. EXIF GPS (JPEG only) is parsed separately and reported in
//!   the preview; it is stored in the record only when the caller sets
//!   [`AttachOptions::keep_gps`] (default off, F-009: GPS only for place-tied
//!   tickets).
//! * Archives (zip, tar, tar.gz): listing only, never extraction. See
//!   [`archive`] for the caps and refusals.
//! * PDF: **deferred.** `lopdf` pulls roughly 40 crates (crypto, brotli, nom)
//!   and parses whole documents into memory; `pdf-extract` is heavier still.
//!   That is too much attack surface and RAM for the core on a 2 GB CM4, so
//!   PDF page count and text extraction are to run in a sandboxed helper
//!   process with time and memory limits. Until then [`Preview::Deferred`] is
//!   returned for PDFs.
//!
//! Previews are memory-hungry, so the store runs at most
//! `max_concurrent_previews` (default 1) at a time. [`make_preview`] is a pure
//! function of an open file and the config, so it can move into a worker
//! process later (WP-8b) without changing callers.
//!
//! macOS note: directory and file syncs use `sync_all` (fsync), which on macOS
//! does not force the drive cache; the platform layer decides whether to use
//! `F_FULLFSYNC`.

#![forbid(unsafe_code)]

pub mod archive;
mod blob;
mod clock;
mod config;
mod error;
mod exif;
mod id;
mod preview;
mod record;
mod sniff;
mod store;
mod thumb;

pub use archive::{ArchiveEntry, ArchiveError, ArchiveKind, ArchiveLimits, ArchiveListing};
pub use blob::{BlobStore, PutOutcome};
pub use clock::{Clock, ManualClock, SystemClock};
pub use config::StoreConfig;
pub use error::{Error, Result};
pub use exif::{Gps, gps_from_jpeg};
pub use id::BlobId;
pub use preview::{Preview, make_preview};
pub use record::{Attachment, AttachmentId, MAX_ADDED_BY, MAX_CAPTION, MAX_FILENAME};
pub use sniff::sniff_media_type;
pub use store::{AttachOptions, AttachmentStore, GcReport, Quarantined};
pub use thumb::Thumbnail;
