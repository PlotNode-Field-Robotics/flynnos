//! Junk data for DISC: malformed and adversarial ledger exports and segment
//! files. Everything is synthetic and deterministic in the seed, so a file that
//! breaks something can be written again from its kind and seed.
//!
//! Two shapes of file are made:
//!
//! * a *ledger export*: records back to back, the bytes `disc::decode_all`
//!   reads and `disc::encode_all` writes;
//! * a *store file*: the `DISCSEG1` segment file `disc-store-file` opens.
//!
//! Every kind starts from a valid history (built with the real `append` and the
//! shipped SHA-256) and damages it in one named way, or it is plain random
//! bytes. The fuzz targets use these files as seeds.
//!
//! std only apart from DISC itself.

#![forbid(unsafe_code)]

use disc::{BASE_LEN, Ctx, Draft, FLAG_BASIS, Record, State, append, encode_all};
use disc_sha256::Sha256Digest;

/// A small deterministic generator (SplitMix64).
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number in `0..n` (`n` must not be 0).
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    pub fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next_u64() as u8).collect()
    }
}

/// Ledger-export kinds, in the order `ledger all` writes them.
pub const LEDGER_KINDS: &[&str] = &[
    "valid",
    "empty",
    "bit-flip",
    "truncated",
    "trailing-junk",
    "random",
    "bad-version",
    "reserved-flags",
    "bad-label",
    "epoch-zero",
    "basis-flag-mismatch",
    "plen-lie",
    "plen-huge",
    "reordered",
    "duplicated",
    "dropped",
    "seal-lie",
    "time-backwards",
];

/// Store-file kinds, in the order `store all` writes them.
pub const STORE_KINDS: &[&str] = &[
    "valid",
    "empty-file",
    "torn-short-magic",
    "torn-mid-header",
    "torn-mid-body",
    "torn-bad-crc-last",
    "corrupt-bad-crc-mid",
    "bad-magic",
    "count-zero",
    "body-len-huge",
    "inner-len-huge",
    "inner-len-overflow",
    "trailing-bytes-in-body",
    "count-too-big",
    "zero-length-records",
    "random",
];

/// A valid history: `batches` batches of 1..=4 records over a few streams.
pub fn valid_history(rng: &mut Rng, batches: usize) -> Vec<Record> {
    let mut state = State::new();
    let mut versions = [0u32; 4];
    let mut t = 1_000_000i64;
    for _ in 0..batches {
        let n = 1 + rng.below(4);
        let mut drafts = Vec::new();
        for _ in 0..n {
            let s = rng.below(versions.len());
            versions[s] += 1;
            let len = rng.below(48);
            drafts.push(Draft {
                kind: 1 + rng.below(5) as u16,
                sv: 1,
                stream: s as u64 + 1,
                sver: versions[s],
                label: rng.below(3) as u8,
                credential: rng.below(8) == 0,
                basis: None,
                payload: rng.bytes(len),
            });
        }
        t += rng.below(5000) as i64;
        let ctx = Ctx {
            t_src: t,
            tsrc: 0,
            ceiling: 2,
            rules: [0u8; 32],
            steps: 1,
            signer: 0,
        };
        // The drafts above are always acceptable, so a refusal is a bug here.
        state = append(&state, &drafts, &ctx, &Sha256Digest).expect("junk: valid batch refused");
    }
    state.records().to_vec()
}

fn encoded(records: &[Record]) -> Vec<u8> {
    encode_all(records).expect("junk: history is canonical")
}

/// Byte offset of the start of every record in `encode_all(records)`.
fn offsets(records: &[Record]) -> Vec<usize> {
    let mut at = 0;
    let mut v = Vec::new();
    for r in records {
        v.push(at);
        at += r.encode().expect("canonical").len();
    }
    v
}

/// One ledger-export file of `kind`, or `None` for an unknown kind.
pub fn ledger(kind: &str, rng: &mut Rng) -> Option<Vec<u8>> {
    let batches = 1 + rng.below(5);
    let recs = valid_history(rng, batches);
    let good = encoded(&recs);
    let offs = offsets(&recs);
    let pick = |rng: &mut Rng| rng.below(recs.len());
    let out = match kind {
        "valid" => good,
        "empty" => Vec::new(),
        "bit-flip" => {
            let mut b = good;
            let i = rng.below(b.len());
            b[i] ^= 1 << rng.below(8);
            b
        }
        "truncated" => {
            let cut = rng.below(good.len());
            good[..cut].to_vec()
        }
        "trailing-junk" => {
            let mut b = good;
            let n = 1 + rng.below(200);
            b.extend(rng.bytes(n));
            b
        }
        "random" => {
            let n = rng.below(600);
            rng.bytes(n)
        }
        // Single header fields, set to a value the format refuses. The chain
        // is not rehashed: these are parse-level attacks.
        "bad-version" => poke(good, &offs, rng, 0, &[0, 2, 0xFF]),
        "reserved-flags" => poke(good, &offs, rng, 36, &[8, 16, 32, 64, 128, 0xF8]),
        "bad-label" => poke(good, &offs, rng, 35, &[5, 6, 0x80, 0xFF]),
        "epoch-zero" => {
            let mut b = good;
            let at = offs[pick(rng)] + 9;
            b[at] = 0;
            b[at + 1] = 0;
            b
        }
        "basis-flag-mismatch" => {
            let mut b = good;
            let at = offs[pick(rng)] + 36;
            b[at] ^= FLAG_BASIS;
            b
        }
        "plen-lie" => {
            let mut b = good;
            let at = offs[pick(rng)] + 37;
            let v = (rng.below(70) as u32).to_be_bytes();
            b[at..at + 4].copy_from_slice(&v);
            b
        }
        "plen-huge" => {
            let mut b = good;
            let at = offs[pick(rng)] + 37;
            let v = [u32::MAX, 0x8000_0000, 0x7FFF_FFFF, u32::MAX - 100][rng.below(4)];
            b[at..at + 4].copy_from_slice(&v.to_be_bytes());
            b
        }
        "reordered" => reshape(&recs, rng, |r, rng| {
            let (a, b) = (rng.below(r.len()), rng.below(r.len()));
            r.swap(a, b);
        }),
        "duplicated" => reshape(&recs, rng, |r, rng| {
            let i = rng.below(r.len());
            let c = r[i].clone();
            r.insert(i, c);
        }),
        "dropped" => reshape(&recs, rng, |r, rng| {
            let i = rng.below(r.len());
            r.remove(i);
        }),
        // One bit flipped in the seal payload (the last record): the payload
        // hash and the seal's own checks both stop matching.
        "seal-lie" => {
            let mut b = good;
            let last = *offs.last().expect("a history has records");
            let at = last + BASE_LEN + rng.below(10);
            b[at] ^= 1 << rng.below(8);
            b
        }
        "time-backwards" => {
            let mut b = good;
            let at = offs[1 + rng.below(recs.len() - 1)] + 11;
            let v = (rng.below(1000) as i64).to_be_bytes();
            b[at..at + 8].copy_from_slice(&v);
            b
        }
        _ => return None,
    };
    Some(out)
}

/// Set byte `field` of a random record's header to one of `values`.
fn poke(mut b: Vec<u8>, offs: &[usize], rng: &mut Rng, field: usize, values: &[u8]) -> Vec<u8> {
    let at = offs[rng.below(offs.len())] + field;
    b[at] = values[rng.below(values.len())];
    b
}

/// Change the record list, then encode what is left. Records that no longer
/// encode (they were never touched, so this does not happen) are skipped.
fn reshape(recs: &[Record], rng: &mut Rng, f: impl FnOnce(&mut Vec<Record>, &mut Rng)) -> Vec<u8> {
    let mut v = recs.to_vec();
    f(&mut v, rng);
    encoded(&v)
}

const MAGIC: &[u8; 8] = b"DISCSEG1";

/// CRC-32 (IEEE 802.3), the same as the store's frame check.
pub fn crc32(parts: &[&[u8]]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for p in parts {
        for &b in *p {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = (c >> 1) ^ (0xEDB8_8320 & (c & 1).wrapping_neg());
            }
        }
    }
    !c
}

/// One frame with a correct CRC: `count`, then `body` as given.
pub fn frame(count: u32, body: &[u8]) -> Vec<u8> {
    let body_len = body.len() as u32;
    let mut f = Vec::new();
    f.extend_from_slice(&count.to_be_bytes());
    f.extend_from_slice(&body_len.to_be_bytes());
    let crc = crc32(&[&count.to_be_bytes(), &body_len.to_be_bytes(), body]);
    f.extend_from_slice(&crc.to_be_bytes());
    f.extend_from_slice(body);
    f
}

/// The body of a frame holding `records`, each with its length prefix.
fn body_of(records: &[Vec<u8>]) -> Vec<u8> {
    let mut body = Vec::new();
    for r in records {
        body.extend_from_slice(&(r.len() as u32).to_be_bytes());
        body.extend_from_slice(r);
    }
    body
}

/// A valid store file: the magic and one frame per batch. Returns the file and
/// the byte offset where each frame starts.
fn valid_store(rng: &mut Rng) -> (Vec<u8>, Vec<usize>) {
    let batches = 1 + rng.below(4);
    let mut file = MAGIC.to_vec();
    let mut starts = Vec::new();
    for _ in 0..batches {
        let n = 1 + rng.below(4);
        let recs: Vec<Vec<u8>> = (0..n)
            .map(|_| {
                let len = rng.below(60);
                rng.bytes(len)
            })
            .collect();
        starts.push(file.len());
        file.extend(frame(n as u32, &body_of(&recs)));
    }
    (file, starts)
}

/// One store file of `kind`, or `None` for an unknown kind.
pub fn store(kind: &str, rng: &mut Rng) -> Option<Vec<u8>> {
    let (good, starts) = valid_store(rng);
    let last = *starts.last().expect("at least one frame");
    let out = match kind {
        "valid" => good,
        "empty-file" => Vec::new(),
        "torn-short-magic" => good[..1 + rng.below(7)].to_vec(),
        // Cut inside the last frame's 12-byte header.
        "torn-mid-header" => good[..last + 1 + rng.below(11)].to_vec(),
        // Cut inside the last frame's body.
        "torn-mid-body" => {
            let cut = last + 12 + rng.below(good.len() - last - 12);
            good[..cut].to_vec()
        }
        // The last frame is whole but its CRC is wrong: looks like a torn tail.
        "torn-bad-crc-last" => {
            let mut b = good;
            b[last + 8 + rng.below(4)] ^= 1 << rng.below(8);
            b
        }
        // A damaged frame that has more frames after it: real corruption. Needs
        // two frames, so one is appended when there is only one.
        "corrupt-bad-crc-mid" => {
            let mut b = good;
            let first = starts[0];
            b.extend(frame(1, &body_of(&[rng.bytes(5)])));
            b[first + 8 + rng.below(4)] ^= 1 << rng.below(8);
            b
        }
        "bad-magic" => {
            let mut b = good;
            b[rng.below(8)] ^= 0x20;
            b
        }
        // Whole, correctly-checksummed frames that are nonsense inside.
        "count-zero" => with_frame(MAGIC, frame(0, &[])),
        "body-len-huge" => {
            let mut b = MAGIC.to_vec();
            b.extend_from_slice(&1u32.to_be_bytes());
            b.extend_from_slice(&u32::MAX.to_be_bytes());
            b.extend_from_slice(&rng.bytes(4));
            b.extend(rng.bytes(16));
            b
        }
        "inner-len-huge" => {
            let mut body = u32::MAX.to_be_bytes().to_vec();
            body.extend(rng.bytes(8));
            with_frame(MAGIC, frame(1, &body))
        }
        "inner-len-overflow" => {
            let mut body = 0xFFFF_FFF0u32.to_be_bytes().to_vec();
            body.extend(rng.bytes(4));
            with_frame(MAGIC, frame(2, &body))
        }
        "trailing-bytes-in-body" => {
            let mut body = body_of(&[rng.bytes(7)]);
            let n = 1 + rng.below(9);
            body.extend(rng.bytes(n));
            with_frame(MAGIC, frame(1, &body))
        }
        "count-too-big" => with_frame(MAGIC, frame(1000, &body_of(&[rng.bytes(7)]))),
        "zero-length-records" => with_frame(MAGIC, frame(3, &body_of(&[vec![], vec![], vec![]]))),
        "random" => {
            let n = rng.below(400);
            rng.bytes(n)
        }
        _ => return None,
    };
    Some(out)
}

fn with_frame(prefix: &[u8], f: Vec<u8>) -> Vec<u8> {
    let mut b = prefix.to_vec();
    b.extend(f);
    b
}

#[cfg(test)]
mod tests;
