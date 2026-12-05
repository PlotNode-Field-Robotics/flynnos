use std::fmt;
use std::str::FromStr;

use crate::error::Error;

/// A blob id: the SHA-256 of the content. Text form `sha256:<64 lower hex>`;
/// the algorithm is in the prefix so it can change later.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlobId(pub [u8; 32]);

const HEX: &[u8; 16] = b"0123456789abcdef";

impl BlobId {
    /// Hash of a byte slice.
    pub fn of(data: &[u8]) -> BlobId {
        BlobId(disc_sha256::sha256(data))
    }

    /// The 64 lowercase hex digits.
    pub fn hex(&self) -> String {
        let mut s = String::with_capacity(64);
        for b in self.0 {
            s.push(HEX[(b >> 4) as usize] as char);
            s.push(HEX[(b & 15) as usize] as char);
        }
        s
    }

    pub(crate) fn from_hex(h: &str) -> Option<BlobId> {
        let b = h.as_bytes();
        if b.len() != 64 {
            return None;
        }
        let mut out = [0u8; 32];
        for (i, pair) in b.chunks(2).enumerate() {
            out[i] = (nib(pair[0])? << 4) | nib(pair[1])?;
        }
        Some(BlobId(out))
    }
}

fn nib(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

impl fmt::Display for BlobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sha256:{}", self.hex())
    }
}

impl fmt::Debug for BlobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "BlobId({self})")
    }
}

impl FromStr for BlobId {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Error> {
        s.strip_prefix("sha256:")
            .and_then(BlobId::from_hex)
            .ok_or_else(|| Error::BadId(s.chars().take(80).collect()))
    }
}
