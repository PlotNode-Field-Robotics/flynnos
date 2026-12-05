//! Attachment records: metadata kept apart from the blob bytes.

use std::fmt;

use crate::error::{Error, Result};
use crate::id::BlobId;

/// Never reused within a store.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct AttachmentId(pub u64);

impl fmt::Display for AttachmentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "att-{}", self.0)
    }
}

const MAGIC: &[u8; 4] = b"FATT";
const VERSION: u8 = 1;
/// Longest accepted text field in an encoded record.
const MAX_FIELD: usize = 64 * 1024;
/// Longest accepted whole record.
const MAX_RECORD: usize = 512 * 1024;

/// One attachment: a named, captioned reference to a blob. Plain data with
/// public fields; [`Attachment::encode`] / [`Attachment::decode`] are its
/// stable storage form (little-endian, length-prefixed, version byte), meant
/// to go into a DISC record later. Times are Unix seconds.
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
        if r.take(1).ok_or_else(|| bad("short"))?[0] != VERSION {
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
/// no control characters, at most 255 bytes.
pub(crate) fn clean_filename(name: &str) -> Result<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let base = base.trim();
    if base.is_empty() || base == "." || base == ".." {
        return Err(Error::Invalid("empty filename".into()));
    }
    if base.chars().any(|c| c.is_control()) {
        return Err(Error::Invalid("filename has control characters".into()));
    }
    let mut end = base.len().min(255);
    while !base.is_char_boundary(end) {
        end -= 1;
    }
    Ok(base[..end].to_string())
}
