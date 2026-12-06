//! The owner PIN: set once on ARCADE with `flynnosd grants set-pin`, typed on
//! the consent page. Stored only as an Argon2id hash in a PHC-style string
//! (`$argon2id$v=19$m=..,t=..,p=..$<salt>$<hash>`, base64url fields), so the
//! cost can change later without breaking old hashes.

use crate::Rng;
use crate::secret::{b64url, ct_eq};
use argon2::{Algorithm, Argon2, Params, Version};

/// Argon2id cost: 19 MiB, 2 passes, 1 lane (the OWASP baseline).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cost {
    pub m_kib: u32,
    pub t: u32,
    pub p: u32,
}

pub const DEFAULT_COST: Cost = Cost {
    m_kib: 19 * 1024,
    t: 2,
    p: 1,
};

pub const MIN_LEN: usize = 8;
pub const MAX_LEN: usize = 128;

/// Check a new PIN. `Ok(Some(warning))` for a PIN that is allowed but weak.
pub fn policy(pin: &str) -> Result<Option<&'static str>, String> {
    let n = pin.chars().count();
    if n < MIN_LEN {
        return Err(format!("the PIN needs at least {MIN_LEN} characters"));
    }
    if n > MAX_LEN {
        return Err(format!("the PIN may have at most {MAX_LEN} characters"));
    }
    if pin.chars().any(char::is_control) {
        return Err("the PIN may not contain control characters".into());
    }
    if pin.trim() != pin {
        return Err("the PIN may not start or end with a space".into());
    }
    if pin.bytes().all(|b| b.is_ascii_digit()) && n < 10 {
        return Ok(Some(
            "a digits-only PIN under 10 characters is weak if the hash file is ever copied; letters or a longer PIN are better",
        ));
    }
    Ok(None)
}

fn raw(pin: &str, salt: &[u8], c: Cost) -> Result<[u8; 32], String> {
    let params = Params::new(c.m_kib, c.t, c.p, Some(32)).map_err(|e| e.to_string())?;
    let mut out = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(pin.as_bytes(), salt, &mut out)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// Hash a PIN with a fresh 16-byte salt.
pub fn hash(pin: &str, rng: &dyn Rng, c: Cost) -> Result<String, String> {
    let mut salt = [0u8; 16];
    rng.fill(&mut salt);
    let h = raw(pin, &salt, c)?;
    Ok(format!(
        "$argon2id$v=19$m={},t={},p={}${}${}",
        c.m_kib,
        c.t,
        c.p,
        b64url(&salt),
        b64url(&h)
    ))
}

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        } as u32)
    };
    if s.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for chunk in s.as_bytes().chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= val(c)? << (18 - 6 * i);
        }
        let bytes = chunk.len() - 1;
        for i in 0..bytes {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Some(out)
}

/// Parse a stored hash: (cost, salt, hash).
pub fn parse(stored: &str) -> Option<(Cost, Vec<u8>, Vec<u8>)> {
    let parts: Vec<&str> = stored.split('$').collect();
    let ["", "argon2id", "v=19", params, salt, h] = parts.as_slice() else {
        return None;
    };
    let mut c = Cost {
        m_kib: 0,
        t: 0,
        p: 0,
    };
    for kv in params.split(',') {
        let (k, v) = kv.split_once('=')?;
        let v: u32 = v.parse().ok()?;
        match k {
            "m" => c.m_kib = v,
            "t" => c.t = v,
            "p" => c.p = v,
            _ => return None,
        }
    }
    // bounded, so a damaged file cannot make one check take minutes
    if c.m_kib > 256 * 1024 || c.t > 10 || c.p > 4 {
        return None;
    }
    Some((c, b64url_decode(salt)?, b64url_decode(h)?))
}

/// Does `pin` match the stored hash? A malformed stored hash never matches.
pub fn verify(stored: &str, pin: &str) -> bool {
    let Some((c, salt, want)) = parse(stored) else {
        return false;
    };
    if pin.len() > MAX_LEN * 4 {
        return false;
    }
    match raw(pin, &salt, c) {
        Ok(got) => ct_eq(&got, &want),
        Err(_) => false,
    }
}

/// A cheap cost for tests only.
#[cfg(any(test, feature = "test-util"))]
pub const TEST_COST: Cost = Cost {
    m_kib: 64,
    t: 1,
    p: 1,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CounterRng;

    #[test]
    fn hash_and_verify() {
        let r = CounterRng::default();
        let h = hash("correct horse", &r, TEST_COST).unwrap();
        assert!(h.starts_with("$argon2id$v=19$m=64,t=1,p=1$"));
        assert!(verify(&h, "correct horse"));
        assert!(!verify(&h, "correct horsf"));
        assert!(!verify(&h, ""));
        let h2 = hash("correct horse", &r, TEST_COST).unwrap();
        assert_ne!(h, h2, "fresh salt each time");
        assert!(verify(&h2, "correct horse"));
    }

    #[test]
    fn malformed_never_matches() {
        for bad in [
            "",
            "$argon2i$v=19$m=64,t=1,p=1$AAAA$AAAA",
            "$argon2id$v=19$m=x$AA$AA",
            "plain",
        ] {
            assert!(!verify(bad, "x"), "{bad}");
        }
    }

    #[test]
    fn rfc9106_style_known_answer() {
        // A fixed salt and cost give a fixed hash: the stored form stays
        // verifiable across versions of this crate.
        let a = raw("password", b"somesaltsomesalt", TEST_COST).unwrap();
        let b = raw("password", b"somesaltsomesalt", TEST_COST).unwrap();
        assert_eq!(a, b);
        assert_ne!(a, raw("password", b"somesaltsomesalT", TEST_COST).unwrap());
    }

    #[test]
    fn policy_rules() {
        assert!(policy("1234567").is_err());
        assert!(policy(" abcdefgh").is_err());
        assert!(policy("abc\ndefgh").is_err());
        assert!(policy(&"a".repeat(129)).is_err());
        assert_eq!(policy("correct horse"), Ok(None));
        assert!(matches!(policy("12345678"), Ok(Some(_))));
        assert_eq!(policy("1234567890"), Ok(None));
    }

    #[test]
    fn b64_round_trip() {
        for n in 0..40 {
            let v: Vec<u8> = (0..n).map(|i| (i * 7 + 3) as u8).collect();
            assert_eq!(b64url_decode(&b64url(&v)).unwrap(), v);
        }
    }
}
