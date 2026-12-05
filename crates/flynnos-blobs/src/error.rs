use std::fmt;
use std::io;

use crate::archive::ArchiveError;

pub type Result<T> = std::result::Result<T, Error>;

/// Everything the store can refuse or fail at.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    /// A single file is over the per-file limit.
    FileTooLarge {
        limit: u64,
    },
    /// Storing it would pass the total limit.
    StoreFull {
        limit: u64,
    },
    NotFound(String),
    /// Another process (or another open) holds the store's lock file.
    Locked,
    /// The attachment's bytes were removed by `forget`.
    Forgotten(String),
    /// A blob id or attachment id that does not parse.
    BadId(String),
    /// Stored bytes no longer match their hash, or a record is damaged.
    Corrupt(String),
    /// Bad caller input (for example an empty or control-character filename).
    Invalid(String),
    Archive(ArchiveError),
    /// The image could not be decoded within the caps.
    Image(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "i/o error: {e}"),
            Error::FileTooLarge { limit } => write!(f, "file is over the {limit} byte limit"),
            Error::StoreFull { limit } => write!(f, "store would pass its {limit} byte limit"),
            Error::NotFound(s) => write!(f, "not found: {s}"),
            Error::Locked => write!(f, "the store is open in another process"),
            Error::Forgotten(s) => write!(f, "forgotten: {s}"),
            Error::BadId(s) => write!(f, "bad id: {s}"),
            Error::Corrupt(s) => write!(f, "corrupt: {s}"),
            Error::Invalid(s) => write!(f, "invalid: {s}"),
            Error::Archive(e) => write!(f, "archive: {e}"),
            Error::Image(s) => write!(f, "image: {s}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::Archive(e) => Some(e),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<ArchiveError> for Error {
    fn from(e: ArchiveError) -> Self {
        Error::Archive(e)
    }
}
