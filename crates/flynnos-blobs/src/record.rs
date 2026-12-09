//! Attachment records: metadata kept apart from the blob bytes.

use std::fmt;

use crate::error::{Error, Result};
use crate::id::BlobId;
use crate::origin::Origin;

/// Never reused within a store.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct AttachmentId(pub u64);

impl fmt::Display for AttachmentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "att-{}", self.0)
    }
}

pub(crate) const MAGIC: &[u8; 4] = b"FATT";
/// Version 2 appends the [`Origin`] byte; version 1 records decode with
/// `Origin::Outside` (see `Attachment::decode`).
pub(crate) const VERSION: u8 = 2;
/// Longest accepted text field in an encoded record.
const MAX_FIELD: usize = 64 * 1024;
/// Longest accepted whole record.
const MAX_RECORD: usize = 512 * 1024;

/// Longest accepted display name, caption and author, in bytes. Longer input
/// is rejected at attach time, never silently cut.
pub const MAX_FILENAME: usize = 255;
pub const MAX_CAPTION: usize = 8 * 1024;
pub const MAX_ADDED_BY: usize = 256;

/// One attachment: a named, captioned reference to a blob. Plain data with
/// public fields; [`Attachment::encode`] / [`Attachment::decode`] are its
/// stable storage form (little-endian, length-prefixed), meant to go into a
/// ledger record later (the store keeps them as files until then). Times are
/// Unix seconds.
///
/// # Versioning plan
///
/// The byte after the magic is the format version, now 2 (2 added the origin
/// label, one byte at the end; a version 1 record decodes as `Origin::Outside`,
/// the safe default for bytes whose source was not recorded). A new version only
/// ever appends fields after the existing ones, and a reader of version N
/// decodes every version up to N (older records get defaults for new fields).
/// A record with a higher version than the reader knows is an error, not a
/// guess, and the store quarantines it instead of dropping it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub id: AttachmentId,
    pub blob: BlobId,
    /// Display name only (no directory parts); never used to pick the type.
    pub filename: String,
    /// Sniffed from magic bytes.
    pub media_type: String,
    pub size: u64,
    pub caption: String,
    pub added_by: String,
    pub added_at: u64,
    /// Photo location in micro-degrees (lat, lon). Present only when the
    /// caller asked to keep it (F-009: place-tied tickets only).
    pub gps_microdeg: Option<(i32, i32)>,
    /// `forget` removed the bytes. The record stays as a tombstone.
    pub forgotten: bool,
    /// `added_at` was read while the clock was unsynced or below the sane
    /// floor, so the value (kept as read) may be wrong.
    pub added_at_untrusted: bool,
    /// Where the content came from; anything but `Own` is shown with the
    /// outside label (FT-293).
    pub origin: Origin,
}

impl Attachment {
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Vec::with_capacity(128 + self.filename.len() + self.caption.len());
        o.extend_from_slice(MAGIC);
        o.push(VERSION);
        o.extend_from_slice(&self.id.0.to_le_bytes());
        o.extend_from_slice(&self.blob.0);
        o.extend_from_slice(&self.size.to_le_bytes());
        o.extend_from_slice(&self.added_at.to_le_bytes());
        for s in [
            &self.filename,
            &self.media_type,
            &self.caption,
            &self.added_by,
        ] {
            let b = &s.as_bytes()[..s.len().min(MAX_FIELD)];
            // Cut on a char boundary if we had to truncate.
            let b = match std::str::from_utf8(b) {
                Ok(_) => b,
                Err(e) => &b[..e.valid_up_to()],
            };
            o.extend_from_slice(&(b.len() as u32).to_le_bytes());
            o.extend_from_slice(b);
        }
        match self.gps_microdeg {
            Some((la, lo)) => {
                o.push(1);
                o.extend_from_slice(&la.to_le_bytes());
                o.extend_from_slice(&lo.to_le_bytes());
            }
            None => o.push(0),
        }
        o.push(u8::from(self.forgotten) | (u8::from(self.added_at_untrusted) << 1));
        o.push(self.origin.code());
        o
    }

    pub fn decode(bytes: &[u8]) -> Result<Attachment> {
        let bad = |m: &str| Error::Corrupt(format!("attachment record: {m}"));
        if bytes.len() > MAX_RECORD {
            return Err(bad("too long"));
        }
        let mut r = Cursor { b: bytes, at: 0 };
        if r.take(4).ok_or_else(|| bad("short"))? != MAGIC {
            return Err(bad("bad magic"));
        }
        let version = r.take(1).ok_or_else(|| bad("short"))?[0];
        if version == 0 || version > VERSION {
            return Err(bad("unknown version"));
        }
        let id = AttachmentId(r.u64().ok_or_else(|| bad("short"))?);
        let mut blob = [0u8; 32];
        blob.copy_from_slice(r.take(32).ok_or_else(|| bad("short"))?);
        let size = r.u64().ok_or_else(|| bad("short"))?;
        let added_at = r.u64().ok_or_else(|| bad("short"))?;
        let mut strs = Vec::with_capacity(4);
        for _ in 0..4 {
            let n = r.u32().ok_or_else(|| bad("short"))? as usize;
            if n > MAX_FIELD {
                return Err(bad("field too long"));
            }
            let raw = r.take(n).ok_or_else(|| bad("short"))?;
            strs.push(String::from_utf8(raw.to_vec()).map_err(|_| bad("text is not valid utf-8"))?);
        }
        let gps = match r.take(1).ok_or_else(|| bad("short"))?[0] {
            0 => None,
            1 => {
                let la = r.u32().ok_or_else(|| bad("short"))? as i32;
                let lo = r.u32().ok_or_else(|| bad("short"))? as i32;
                Some((la, lo))
            }
            _ => return Err(bad("bad gps flag")),
        };
        let flags = r.take(1).ok_or_else(|| bad("short"))?[0];
        if flags & !0b11 != 0 {
            return Err(bad("bad flags"));
        }
        let (forgotten, added_at_untrusted) = (flags & 1 != 0, flags & 2 != 0);
        let origin = if version >= 2 {
            let c = r.take(1).ok_or_else(|| bad("short"))?[0];
            Origin::from_code(c).ok_or_else(|| bad("bad origin"))?
        } else {
            Origin::Outside
        };
        if r.at != bytes.len() {
            return Err(bad("trailing bytes"));
        }
        let added_by = strs.pop().unwrap();
        let caption = strs.pop().unwrap();
        let media_type = strs.pop().unwrap();
        let filename = strs.pop().unwrap();
        Ok(Attachment {
            id,
            blob: BlobId(blob),
            filename,
            media_type,
            size,
            caption,
            added_by,
            added_at,
            gps_microdeg: gps,
            forgotten,
            added_at_untrusted,
            origin,
        })
    }
}

struct Cursor<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.b.get(self.at..end)?;
        self.at = end;
        Some(s)
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
}

/// Reduce a caller-supplied name to a safe display name: last path component,
/// no control characters, at most 255 bytes (longer is an error).
pub(crate) fn clean_filename(name: &str) -> Result<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let base = base.trim();
    if base.is_empty() || base == "." || base == ".." {
        return Err(Error::Invalid("empty filename".into()));
    }
    if base.chars().any(|c| c.is_control()) {
        return Err(Error::Invalid("filename has control characters".into()));
    }
    if base.len() > MAX_FILENAME {
        return Err(Error::Invalid(format!(
            "filename is over {MAX_FILENAME} bytes"
        )));
    }
    Ok(base.to_string())
}

/// Reject over-long caption or author text (and control characters in the
/// author, which is an identifier).
pub(crate) fn check_text(caption: &str, added_by: &str) -> Result<()> {
    if caption.len() > MAX_CAPTION {
        return Err(Error::Invalid(format!(
            "caption is over {MAX_CAPTION} bytes"
        )));
    }
    if added_by.len() > MAX_ADDED_BY || added_by.chars().any(|c| c.is_control()) {
        return Err(Error::Invalid(format!(
            "added_by is over {MAX_ADDED_BY} bytes or has control characters"
        )));
    }
    Ok(())
}
