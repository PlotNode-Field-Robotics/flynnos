use crate::archive::{ArchiveError, ArchiveListing};
use crate::exif::Gps;
use crate::thumb::Thumbnail;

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
