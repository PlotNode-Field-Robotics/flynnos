//! Archive listing. LIST ONLY: nothing is ever extracted or written, and
//! archives inside archives are listed as entries but never opened.
//!
//! Refused (the whole listing fails, so a hostile archive shows no preview):
//! * more than [`ArchiveLimits::max_entries`] entries;
//! * more than [`ArchiveLimits::max_total_uncompressed`] bytes in total;
//! * a compression ratio above [`ArchiveLimits::max_ratio`] (per entry above
//!   1 MiB, and overall);
//! * any path that is absolute, has a drive prefix, a NUL, or a `..` component
//!   (either slash direction);
//! * symlinks, hardlinks, and device/fifo/socket entries;
//! * zip entries whose data ranges overlap (the overlap-bomb construction);
//! * truncated or malformed structure.
//!
//! Zip is listed from the central directory only (no entry data is read).
//! Tar and tar.gz are streamed header by header; entry data is skipped, and for
//! tar.gz the decompressed byte count is capped as it goes.

use std::fmt;
use std::io::{Read, Seek};

mod tar;
mod zip;

pub use tar::{list_tar, list_tar_gz};
pub use zip::list_zip;

/// Caps for listing. Defaults are generous for real archives and small enough
/// for a 2 GB machine.
#[derive(Debug, Clone)]
pub struct ArchiveLimits {
    pub max_entries: usize,
    pub max_total_uncompressed: u64,
    /// Uncompressed / compressed.
    pub max_ratio: u64,
    pub max_path_len: usize,
    /// Zip central directory is read into memory; refuse bigger ones.
    pub max_central_dir_bytes: u64,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        ArchiveLimits {
            max_entries: 10_000,
            max_total_uncompressed: 2 * 1024 * 1024 * 1024,
            max_ratio: 200,
            max_path_len: 4096,
            max_central_dir_bytes: 8 * 1024 * 1024,
        }
    }
}

/// Ratio checks ignore data below this size (tiny files compress wildly).
pub(crate) const RATIO_FLOOR: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveKind {
    Zip,
    Tar,
    TarGz,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// As stored (already checked safe).
    pub path: String,
    pub size: u64,
    /// Zip only.
    pub compressed_size: Option<u64>,
    pub is_dir: bool,
    pub encrypted: bool,
    /// The name looks like an archive; it is listed, never opened.
    pub looks_like_archive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveListing {
    pub kind: ArchiveKind,
    pub entries: Vec<ArchiveEntry>,
    pub total_uncompressed: u64,
    /// Zip: sum of entry compressed sizes. Tar.gz: compressed bytes read.
    pub total_compressed: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveError {
    /// Not this kind of archive at all.
    NotAnArchive,
    Malformed(String),
    Truncated,
    TooManyEntries {
        limit: usize,
    },
    TooLarge {
        limit: u64,
    },
    RatioTooHigh {
        limit: u64,
    },
    UnsafePath(String),
    /// Symlink or hardlink.
    Link(String),
    /// Device, fifo or socket.
    SpecialFile(String),
    /// Zip entries whose data overlaps.
    Overlap,
    Io(String),
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArchiveError::NotAnArchive => write!(f, "not an archive of this kind"),
            ArchiveError::Malformed(m) => write!(f, "malformed archive: {m}"),
            ArchiveError::Truncated => write!(f, "archive is truncated"),
            ArchiveError::TooManyEntries { limit } => write!(f, "more than {limit} entries"),
            ArchiveError::TooLarge { limit } => write!(f, "more than {limit} bytes uncompressed"),
            ArchiveError::RatioTooHigh { limit } => {
                write!(f, "compression ratio above {limit}")
            }
            ArchiveError::UnsafePath(p) => write!(f, "unsafe path {p:?}"),
            ArchiveError::Link(p) => write!(f, "link entry {p:?}"),
            ArchiveError::SpecialFile(p) => write!(f, "special file entry {p:?}"),
            ArchiveError::Overlap => write!(f, "entries overlap"),
            ArchiveError::Io(m) => write!(f, "i/o: {m}"),
        }
    }
}

impl std::error::Error for ArchiveError {}

impl From<std::io::Error> for ArchiveError {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::UnexpectedEof => ArchiveError::Truncated,
            std::io::ErrorKind::InvalidData => ArchiveError::Malformed(e.to_string()),
            _ => ArchiveError::Io(e.to_string()),
        }
    }
}

/// Reject names that could escape a directory if someone later extracted them.
pub(crate) fn check_path(path: &str, limits: &ArchiveLimits) -> Result<(), ArchiveError> {
    let bad = || ArchiveError::UnsafePath(path.chars().take(120).collect());
    if path.is_empty() || path.len() > limits.max_path_len || path.contains('\0') {
        return Err(bad());
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(bad());
    }
    let b = path.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return Err(bad());
    }
    if path.split(['/', '\\']).any(|c| c == "..") {
        return Err(bad());
    }
    Ok(())
}

pub(crate) fn looks_like_archive(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    [
        ".zip", ".tar", ".gz", ".tgz", ".bz2", ".xz", ".zst", ".7z", ".rar", ".jar", ".apk",
    ]
    .iter()
    .any(|e| p.ends_with(e))
}

/// Decide the archive kind from magic bytes and list it. `src` must be
/// seekable (zip is listed from the end of the file).
pub fn list_archive<R: Read + Seek>(
    mut src: R,
    media_type: &str,
    limits: &ArchiveLimits,
) -> Result<ArchiveListing, ArchiveError> {
    match media_type {
        "application/zip" => list_zip(&mut src, limits),
        "application/x-tar" => list_tar(&mut src, limits),
        "application/gzip" => list_tar_gz(&mut src, limits),
        _ => Err(ArchiveError::NotAnArchive),
    }
}
