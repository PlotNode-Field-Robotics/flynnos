//! Frame format of the local protocol (no encryption, no login).
//!
//! ```text
//! aa 02 | len u16 LE | crc8 of those 4 | flags | 4-byte sequence | 2 bytes (product
//! tag) | src | dst | cmd_set | cmd_id | payload (len bytes) | crc16 LE of all before
//! ```
//! 16 header bytes, `len` payload bytes, 2 trailer bytes. A request from this
//! program has src 0x20 and zeros in the flags, sequence and tag bytes. When
//! bits 5-6 of `flags` equal 1 the payload is XORed with the byte after
//! `flags`; the DELTA Pro does not do this, but the decoder honours it.

use crate::crc::{crc8, crc16};

pub const MAGIC: [u8; 2] = [0xaa, 0x02];
pub const HEADER_LEN: usize = 16;
pub const OVERHEAD: usize = 18;
/// Largest payload accepted (the biggest seen is 188). A larger length is noise.
pub const MAX_PAYLOAD: usize = 1024;
/// Source address this program uses in requests.
pub const SRC_US: u8 = 0x20;

/// Identifies what a frame is: (src, cmd_set, cmd_id).
pub type Key = (u8, u8, u8);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub src: u8,
    pub dst: u8,
    pub cmd_set: u8,
    pub cmd_id: u8,
    pub payload: Vec<u8>,
}

impl Frame {
    pub fn key(&self) -> Key {
        (self.src, self.cmd_set, self.cmd_id)
    }
}

/// Build a request for `dst`.
pub fn encode(dst: u8, cmd_set: u8, cmd_id: u8, data: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(OVERHEAD + data.len());
    b.extend_from_slice(&MAGIC);
    b.extend_from_slice(&(data.len() as u16).to_le_bytes());
    b.push(crc8(&b[..4]));
    b.extend_from_slice(&[0x0d, 0, 0, 0, 0, 0, 0, SRC_US, dst, cmd_set, cmd_id]);
    b.extend_from_slice(data);
    let c = crc16(&b);
    b.extend_from_slice(&c.to_le_bytes());
    b
}

/// Stream decoder: feed bytes, take frames. Resynchronises after noise.
#[derive(Default)]
pub struct FrameReader {
    buf: Vec<u8>,
    /// Bytes thrown away while looking for the next good frame.
    pub dropped: u64,
}

impl FrameReader {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
        if self.buf.len() > 64 * 1024 {
            self.dropped += self.buf.len() as u64;
            self.buf.clear();
        }
    }

    fn drop_one(&mut self) {
        self.buf.remove(0);
        self.dropped += 1;
    }

    pub fn next_frame(&mut self) -> Option<Frame> {
        loop {
            match self.buf.first() {
                None => return None,
                Some(&b) if b != MAGIC[0] => {
                    self.drop_one();
                    continue;
                }
                _ => {}
            }
            if self.buf.len() >= 2 && self.buf[1] != MAGIC[1] {
                self.drop_one();
                continue;
            }
            if self.buf.len() < 5 {
                return None;
            }
            let size = usize::from(u16::from_le_bytes([self.buf[2], self.buf[3]]));
            if size > MAX_PAYLOAD || crc8(&self.buf[..4]) != self.buf[4] {
                self.drop_one();
                continue;
            }
            let total = OVERHEAD + size;
            if self.buf.len() < total {
                return None;
            }
            let want = crc16(&self.buf[..total - 2]);
            let got = u16::from_le_bytes([self.buf[total - 2], self.buf[total - 1]]);
            if want != got {
                self.drop_one();
                continue;
            }
            let f: Vec<u8> = self.buf.drain(..total).collect();
            let mut payload = f[HEADER_LEN..HEADER_LEN + size].to_vec();
            if (f[5] >> 5) & 3 == 1 {
                let k = f[6];
                for v in &mut payload {
                    *v ^= k;
                }
            }
            return Some(Frame {
                src: f[12],
                dst: f[13],
                cmd_set: f[14],
                cmd_id: f[15],
                payload,
            });
        }
    }
}

/// Hex helpers for fixtures and the bench dump.
pub fn to_hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    (0..s.len() / 2)
        .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_matches_the_reference_builder() {
        // product info request for the power-delivery board (dst 2, set 1, id 5)
        assert_eq!(
            to_hex(&encode(2, 1, 5, &[])),
            to_hex(&{
                let mut v = vec![0xaa, 0x02, 0, 0];
                v.push(crc8(&v));
                v.extend_from_slice(&[0x0d, 0, 0, 0, 0, 0, 0, 0x20, 2, 1, 5]);
                let c = crc16(&v);
                v.extend_from_slice(&c.to_le_bytes());
                v
            })
        );
        let f = encode(4, 32, 66, &[1, 255, 255, 255, 255, 255, 255]);
        assert_eq!(f.len(), OVERHEAD + 7);
        assert_eq!(&f[..2], &MAGIC);
        assert_eq!(f[2], 7);
    }

    #[test]
    fn roundtrip_with_noise_and_split_delivery() {
        let a = encode(3, 32, 49, &[90]);
        let b = encode(4, 32, 2, &[]);
        let mut stream = vec![0x00, 0xaa, 0x55];
        stream.extend_from_slice(&a);
        stream.extend_from_slice(&[0xaa, 0x02, 0x01]);
        stream.extend_from_slice(&b);
        let mut r = FrameReader::new();
        let mut out = Vec::new();
        for chunk in stream.chunks(5) {
            r.push(chunk);
            while let Some(f) = r.next_frame() {
                out.push(f);
            }
        }
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].key(), (SRC_US, 32, 49));
        assert_eq!(out[0].payload, vec![90]);
        assert_eq!(out[1].dst, 4);
        assert!(r.dropped > 0);
    }

    #[test]
    fn bad_crc_is_skipped_and_the_next_frame_survives() {
        let mut bad = encode(3, 32, 49, &[90]);
        let n = bad.len();
        bad[n - 1] ^= 0xff;
        let good = encode(3, 32, 51, &[10]);
        let mut r = FrameReader::new();
        r.push(&bad);
        r.push(&good);
        let f = r.next_frame().expect("good frame");
        assert_eq!(f.cmd_id, 51);
        assert!(r.next_frame().is_none());
    }

    #[test]
    fn absurd_length_is_noise() {
        let mut v = vec![0xaa, 0x02, 0xff, 0xff];
        v.push(crc8(&v));
        v.extend_from_slice(&[0; 20]);
        let mut r = FrameReader::new();
        r.push(&v);
        assert!(r.next_frame().is_none());
    }

    #[test]
    fn obfuscated_payload_is_unmasked() {
        let mut f = encode(2, 32, 2, &[1 ^ 0x5a, 2 ^ 0x5a]);
        f[5] = 0x20; // bits 5-6 = 1
        f[6] = 0x5a;
        let n = f.len();
        let c = crc16(&f[..n - 2]);
        f[n - 2..].copy_from_slice(&c.to_le_bytes());
        let mut r = FrameReader::new();
        r.push(&f);
        assert_eq!(r.next_frame().unwrap().payload, vec![1, 2]);
    }

    #[test]
    fn hex_helpers() {
        assert_eq!(from_hex("00ff10").unwrap(), vec![0, 255, 16]);
        assert!(from_hex("0").is_none());
        assert!(from_hex("zz").is_none());
        assert_eq!(to_hex(&[0, 255]), "00ff");
    }
}
