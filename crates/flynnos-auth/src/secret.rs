//! Opaque secrets (tokens, codes, cookies), their hashes, and PKCE S256.
//!
//! A secret is 32 random bytes, base64url without padding, behind a prefix
//! that says what it is (`fos_at_` access, `fos_rt_` refresh, `fos_ac_` auth
//! code, `fos_ck_` consent cookie) so secret scanning can spot one. Only
//! [`hash`] of a secret is ever stored or logged (logs: [`short`]).

use crate::Rng;

pub const ACCESS: &str = "fos_at_";
pub const REFRESH: &str = "fos_rt_";
pub const CODE: &str = "fos_ac_";
pub const COOKIE: &str = "fos_ck_";
/// The browser extension's scoped token (F-064.5).
pub const EXT_TOKEN: &str = "fos_xt_";
/// The extension's one-time authorize code.
pub const EXT_CODE: &str = "fos_xc_";

const B64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// base64url without padding (RFC 4648 §5).
pub fn b64url(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let chars = chunk.len() + 1;
        for i in 0..chars {
            out.push(B64URL[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// Lowercase hex.
pub fn hex(data: &[u8]) -> String {
    const H: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(data.len() * 2);
    for b in data {
        s.push(H[usize::from(b >> 4)] as char);
        s.push(H[usize::from(b & 15)] as char);
    }
    s
}

/// A new secret: `prefix` + base64url of 32 random bytes.
pub fn new_secret(rng: &dyn Rng, prefix: &str) -> String {
    let mut b = [0u8; 32];
    rng.fill(&mut b);
    format!("{prefix}{}", b64url(&b))
}

/// A random id: `n` bytes as hex.
pub fn new_id(rng: &dyn Rng, n: usize) -> String {
    let mut b = vec![0u8; n];
    rng.fill(&mut b);
    hex(&b)
}

/// The stored form of a secret: hex SHA-256.
pub fn hash(secret: &str) -> String {
    hex(&disc_sha256::sha256(secret.as_bytes()))
}

/// The 8 hex characters of a hash that logs may carry.
pub fn short(hash: &str) -> &str {
    hash.get(..8).unwrap_or(hash)
}

/// Does `s` look like a secret of this kind (prefix and 43 base64url chars)?
/// Cheap shape check before any lookup.
pub fn shaped(s: &str, prefix: &str) -> bool {
    s.strip_prefix(prefix)
        .is_some_and(|r| r.len() == 43 && r.bytes().all(|b| B64URL.contains(&b)))
}

/// Crockford base32 display id like `K7Q-4MD` (30 bits), for a person to
/// match a consent page with `flynnosd grants pending`.
pub fn display_id(rng: &dyn Rng) -> String {
    const C: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = [0u8; 6];
    rng.fill(&mut b);
    let s: String = b.iter().map(|x| C[usize::from(x & 31)] as char).collect();
    format!("{}-{}", &s[..3], &s[3..])
}

/// PKCE (RFC 7636 §4.1): 43 to 128 unreserved characters.
pub fn verifier_ok(v: &str) -> bool {
    (43..=128).contains(&v.len())
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
}

/// An S256 challenge is base64url of 32 bytes: 43 characters.
pub fn challenge_ok(c: &str) -> bool {
    c.len() == 43 && c.bytes().all(|b| B64URL.contains(&b))
}

/// `BASE64URL(SHA256(verifier))`.
pub fn s256(verifier: &str) -> String {
    b64url(&disc_sha256::sha256(verifier.as_bytes()))
}

/// Equality that does not stop at the first difference.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CounterRng;

    #[test]
    fn b64url_vectors() {
        // RFC 4648 §10, url alphabet, no padding
        assert_eq!(b64url(b""), "");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64url(b"fo"), "Zm8");
        assert_eq!(b64url(b"foo"), "Zm9v");
        assert_eq!(b64url(b"foobar"), "Zm9vYmFy");
        assert_eq!(b64url(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn rfc7636_appendix_b() {
        let v = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        assert!(verifier_ok(v));
        let c = s256(v);
        assert_eq!(c, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        assert!(challenge_ok(&c));
        assert!(!verifier_ok("short"));
        assert!(!verifier_ok(&"a".repeat(129)));
        assert!(!verifier_ok(&format!("{}+", "a".repeat(43))));
    }

    #[test]
    fn secrets_are_shaped_and_distinct() {
        let r = CounterRng::default();
        let a = new_secret(&r, ACCESS);
        let b = new_secret(&r, ACCESS);
        assert_ne!(a, b);
        assert!(shaped(&a, ACCESS));
        assert!(!shaped(&a, REFRESH));
        assert!(!shaped("fos_at_short", ACCESS));
        assert_eq!(hash(&a).len(), 64);
        assert_eq!(short(&hash(&a)).len(), 8);
        let d = display_id(&r);
        assert_eq!(d.len(), 7);
        assert_eq!(&d[3..4], "-");
    }

    #[test]
    fn ct_eq_works() {
        assert!(ct_eq(b"abc", b"abc"));
        assert!(!ct_eq(b"abc", b"abd"));
        assert!(!ct_eq(b"abc", b"ab"));
    }
}
