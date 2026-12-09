//! Public keys: COSE_Key (RFC 9052) parsing for the two algorithms we take,
//! signature checks, and the stored form.
//!
//! - ES256: COSE kty 2 (EC2), alg -7, crv 1 (P-256), 32-byte x and y. Held as
//!   the 65-byte uncompressed point `04 || x || y`; signatures are ASN.1 DER.
//!   Whether the point lies on the curve is checked by `ring` when a
//!   signature is verified, not at registration (a bad point can never sign
//!   in; it cannot make a wrong signature pass).
//! - EdDSA: kty 1 (OKP), alg -8, crv 6 (Ed25519), 32-byte x; 64-byte signatures.
//!
//! Anything else (RS256, ES384, other curves, extra or missing parameters
//! that change meaning) is refused.

use crate::cbor::{self, Value};
use crate::error::Error;
use ring::signature::{ECDSA_P256_SHA256_ASN1, ED25519, UnparsedPublicKey};

/// COSE algorithm numbers.
pub const COSE_ES256: i64 = -7;
pub const COSE_EDDSA: i64 = -8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PublicKey {
    /// `04 || x || y`.
    Es256([u8; 65]),
    Ed25519([u8; 32]),
}

impl PublicKey {
    pub fn alg_name(&self) -> &'static str {
        match self {
            PublicKey::Es256(_) => "es256",
            PublicKey::Ed25519(_) => "eddsa",
        }
    }

    pub fn cose_alg(&self) -> i64 {
        match self {
            PublicKey::Es256(_) => COSE_ES256,
            PublicKey::Ed25519(_) => COSE_EDDSA,
        }
    }

    /// The raw key bytes (for storage).
    pub fn key_bytes(&self) -> &[u8] {
        match self {
            PublicKey::Es256(k) => k,
            PublicKey::Ed25519(k) => k,
        }
    }

    /// Rebuild from the stored `(alg_name, bytes)` pair.
    pub fn from_stored(alg: &str, bytes: &[u8]) -> Result<PublicKey, Error> {
        match alg {
            "es256" => {
                let k: [u8; 65] = bytes.try_into().map_err(|_| Error::BadKey)?;
                if k[0] != 4 {
                    return Err(Error::BadKey);
                }
                Ok(PublicKey::Es256(k))
            }
            "eddsa" => Ok(PublicKey::Ed25519(
                bytes.try_into().map_err(|_| Error::BadKey)?,
            )),
            _ => Err(Error::UnsupportedAlgorithm),
        }
    }

    /// Parse a COSE_Key that must be the whole of `data`.
    pub fn from_cose(data: &[u8]) -> Result<PublicKey, Error> {
        Self::from_cose_value(&cbor::decode(data)?)
    }

    pub fn from_cose_value(v: &Value) -> Result<PublicKey, Error> {
        if !matches!(v, Value::Map(_)) {
            return Err(Error::BadKey);
        }
        // Only the parameters we use: anything else (a private key `-4`, key
        // ops, odd extras) is refused rather than ignored.
        let Value::Map(entries) = v else {
            return Err(Error::BadKey);
        };
        let allowed: &[i64] = &[1, 3, -1, -2, -3];
        if entries
            .iter()
            .any(|(k, _)| !matches!(k, Value::Int(i) if allowed.contains(i)))
        {
            return Err(Error::BadKey);
        }
        let kty = v.get_int(1).and_then(Value::as_int).ok_or(Error::BadKey)?;
        let alg = v.get_int(3).and_then(Value::as_int).ok_or(Error::BadKey)?;
        let crv = v.get_int(-1).and_then(Value::as_int).ok_or(Error::BadKey)?;
        let x = v
            .get_int(-2)
            .and_then(Value::as_bytes)
            .ok_or(Error::BadKey)?;
        match (kty, alg, crv) {
            (2, COSE_ES256, 1) => {
                let y = v
                    .get_int(-3)
                    .and_then(Value::as_bytes)
                    .ok_or(Error::BadKey)?;
                if x.len() != 32 || y.len() != 32 {
                    return Err(Error::BadKey);
                }
                let mut k = [0u8; 65];
                k[0] = 4;
                k[1..33].copy_from_slice(x);
                k[33..].copy_from_slice(y);
                Ok(PublicKey::Es256(k))
            }
            (1, COSE_EDDSA, 6) => {
                if v.get_int(-3).is_some() {
                    return Err(Error::BadKey);
                }
                Ok(PublicKey::Ed25519(x.try_into().map_err(|_| Error::BadKey)?))
            }
            (2 | 1, _, _) => Err(Error::UnsupportedAlgorithm),
            _ => Err(Error::BadKey),
        }
    }

    /// Does `sig` sign `msg` under this key?
    pub fn verify(&self, msg: &[u8], sig: &[u8]) -> bool {
        match self {
            PublicKey::Es256(k) => UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, k)
                .verify(msg, sig)
                .is_ok(),
            PublicKey::Ed25519(k) => UnparsedPublicKey::new(&ED25519, k).verify(msg, sig).is_ok(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_round_trip_and_refusals() {
        let k = PublicKey::Ed25519([7; 32]);
        assert_eq!(
            PublicKey::from_stored(k.alg_name(), k.key_bytes()).unwrap(),
            k
        );
        let mut e = [9u8; 65];
        e[0] = 4;
        let k = PublicKey::Es256(e);
        assert_eq!(
            PublicKey::from_stored(k.alg_name(), k.key_bytes()).unwrap(),
            k
        );
        assert_eq!(
            PublicKey::from_stored("es256", &[4; 10]),
            Err(Error::BadKey)
        );
        assert_eq!(
            PublicKey::from_stored("es256", &[2; 65]),
            Err(Error::BadKey),
            "not uncompressed"
        );
        assert_eq!(
            PublicKey::from_stored("rs256", &[0; 32]),
            Err(Error::UnsupportedAlgorithm)
        );
    }

    #[test]
    fn cose_refusals() {
        // map {1: 3 (RSA), 3: -257}
        let rsa = [0xa2, 0x01, 0x03, 0x03, 0x39, 0x01, 0x00];
        assert!(PublicKey::from_cose(&rsa).is_err());
        assert!(PublicKey::from_cose(&[0x01]).is_err());
        assert!(PublicKey::from_cose(&[]).is_err());
        // an OKP key carrying a private part (-4) is refused, not ignored
        let mut with_d = vec![0xa5, 0x01, 0x01, 0x03, 0x27, 0x20, 0x06, 0x21, 0x58, 0x20];
        with_d.extend_from_slice(&[7; 32]);
        with_d.extend_from_slice(&[0x23, 0x58, 0x20]);
        with_d.extend_from_slice(&[9; 32]);
        assert_eq!(PublicKey::from_cose(&with_d), Err(Error::BadKey));
        // the same key without it is fine
        let mut ok = vec![0xa4, 0x01, 0x01, 0x03, 0x27, 0x20, 0x06, 0x21, 0x58, 0x20];
        ok.extend_from_slice(&[7; 32]);
        assert_eq!(
            PublicKey::from_cose(&ok).unwrap(),
            PublicKey::Ed25519([7; 32])
        );
    }
}
