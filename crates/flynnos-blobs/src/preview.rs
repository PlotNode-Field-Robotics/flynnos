use std::fs::File;
use std::io::Seek;
use std::sync::{Condvar, Mutex};

use crate::archive::{ArchiveError, ArchiveListing, list_archive};
use crate::config::StoreConfig;
use crate::error::{Error, Result};
use crate::exif::{Gps, gps_from_jpeg};
use crate::thumb::{Thumbnail, is_image, make_thumbnail};

/// A small derived view of a blob. Built on demand from the stored bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preview {
    /// Thumbnail (no metadata inside) plus any GPS found in the original.
    /// The GPS is reported here and is not stored unless the caller opts in.
    Image {
        thumbnail: Thumbnail,
        gps: Option<Gps>,
    },
    /// The image could not be decoded within the caps.
    ImageRefused(String),
    Archive(ArchiveListing),
    /// The archive tripped a safety cap or is damaged; nothing is shown.
    ArchiveRefused(ArchiveError),
    /// Made later by a sandboxed helper (PDF text and page count).
    Deferred(&'static str),
    /// No preview for this type.
    None,
}

/// Build a preview from an open blob file. Pure: it touches no store state,
/// so it can run in a separate worker process (WP-8b) that is handed the file
/// and the config and sends back the `Preview`. The store calls it in-process
/// for now, under a concurrency limit.
pub fn make_preview(mut f: File, media_type: &str, cfg: &StoreConfig) -> Result<Preview> {
    if is_image(media_type) {
        return match make_thumbnail(
            &f,
            media_type,
            cfg.thumb_max_dim,
            cfg.max_image_pixels,
            cfg.max_image_alloc,
        ) {
            Ok(thumbnail) => {
                f.rewind()?;
                let gps = if media_type == "image/jpeg" {
                    gps_from_jpeg(&f)
                } else {
                    None
                };
                Ok(Preview::Image { thumbnail, gps })
            }
            Err(Error::Image(m)) => Ok(Preview::ImageRefused(m)),
            Err(e) => Err(e),
        };
    }
    match media_type {
        "application/zip" | "application/x-tar" | "application/gzip" => {
            match list_archive(f, media_type, &cfg.archive) {
                Ok(l) => Ok(Preview::Archive(l)),
                Err(ArchiveError::NotAnArchive) if media_type == "application/gzip" => {
                    Ok(Preview::None)
                }
                Err(e) => Ok(Preview::ArchiveRefused(e)),
            }
        }
        "application/pdf" => Ok(Preview::Deferred(
            "PDF page count and text run in a sandboxed helper, not built yet",
        )),
        _ => Ok(Preview::None),
    }
}

/// Counting semaphore for previews (used by the in-process preview, a test
/// feature).
#[cfg_attr(not(any(test, feature = "in-process-preview")), allow(dead_code))]
pub(crate) struct Gate {
    free: Mutex<usize>,
    cv: Condvar,
}

#[cfg_attr(not(any(test, feature = "in-process-preview")), allow(dead_code))]
pub(crate) struct Permit<'a>(&'a Gate);

#[cfg_attr(not(any(test, feature = "in-process-preview")), allow(dead_code))]
impl Gate {
    pub(crate) fn new(n: usize) -> Gate {
        Gate {
            free: Mutex::new(n.max(1)),
            cv: Condvar::new(),
        }
    }
    pub(crate) fn acquire(&self) -> Permit<'_> {
        let mut free = crate::blob::lock(&self.free);
        while *free == 0 {
            free = self.cv.wait(free).unwrap_or_else(|e| e.into_inner());
        }
        *free -= 1;
        Permit(self)
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *crate::blob::lock(&self.0.free) += 1;
        self.0.cv.notify_one();
    }
}
