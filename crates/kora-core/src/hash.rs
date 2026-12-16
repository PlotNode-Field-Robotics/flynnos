//! Stable, dependency-free hashing for ids (FNV-1a, 64 bit).
//!
//! These hashes name things (template ids, fingerprints, plan ids). They are
//! not a security boundary: an order's integrity comes from its signature,
//! which lives in the service crates.

const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const PRIME: u64 = 0x0000_0100_0000_01b3;

/// FNV-1a over the parts, with a 0x1f separator between parts so that
/// `["ab", "c"]` and `["a", "bc"]` differ.
pub fn fnv64(parts: &[&str]) -> u64 {
    let mut h = OFFSET;
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            h ^= 0x1f;
            h = h.wrapping_mul(PRIME);
        }
        for b in part.as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(PRIME);
        }
    }
    h
}

/// `prefix` followed by the 16 hex digits of [`fnv64`].
pub fn id(prefix: &str, parts: &[&str]) -> String {
    format!("{prefix}{:016x}", fnv64(parts))
}
