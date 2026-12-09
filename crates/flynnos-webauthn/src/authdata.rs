//! authenticatorData (WebAuthn §6.1): `rpIdHash(32) | flags(1) | counter(4)`,
//! then, if the AT flag is set, `aaguid(16) | credIdLen(2) | credId | COSE key`,
//! then, if the ED flag is set, a CBOR map of extensions. Nothing may follow.

use crate::cbor::{self, Value};
use crate::error::Error;
use crate::key::PublicKey;

pub const FLAG_UP: u8 = 0x01;
pub const FLAG_UV: u8 = 0x04;
pub const FLAG_BE: u8 = 0x08;
pub const FLAG_BS: u8 = 0x10;
pub const FLAG_AT: u8 = 0x40;
pub const FLAG_ED: u8 = 0x80;

/// Credential ids are at most 1023 bytes (WebAuthn §4).
pub const MAX_CREDENTIAL_ID: usize = 1023;

#[derive(Debug)]
pub struct Attested {
    pub aaguid: [u8; 16],
    pub credential_id: Vec<u8>,
    pub public_key: PublicKey,
}

#[derive(Debug)]
pub struct AuthData {
    pub rp_id_hash: [u8; 32],
    pub flags: u8,
    pub counter: u32,
    pub attested: Option<Attested>,
}

impl AuthData {
    pub fn user_present(&self) -> bool {
        self.flags & FLAG_UP != 0
    }
    pub fn user_verified(&self) -> bool {
        self.flags & FLAG_UV != 0
    }
    pub fn backup_eligible(&self) -> bool {
        self.flags & FLAG_BE != 0
    }
    pub fn backed_up(&self) -> bool {
        self.flags & FLAG_BS != 0
    }
}

/// `want_attested`: registration (AT must be set) or assertion (AT must not).
pub fn parse(data: &[u8], want_attested: bool) -> Result<AuthData, Error> {
    if data.len() < 37 {
        return Err(Error::BadAuthData);
    }
    let rp_id_hash: [u8; 32] = data[..32].try_into().unwrap();
    let flags = data[32];
    let counter = u32::from_be_bytes(data[33..37].try_into().unwrap());
    if (flags & FLAG_AT != 0) != want_attested {
        return Err(Error::BadAuthData);
    }
    let mut pos = 37;
    let mut attested = None;
    if want_attested {
        let head = data.get(pos..pos + 18).ok_or(Error::BadAuthData)?;
        let aaguid: [u8; 16] = head[..16].try_into().unwrap();
        let id_len = usize::from(u16::from_be_bytes([head[16], head[17]]));
        pos += 18;
        if id_len == 0 || id_len > MAX_CREDENTIAL_ID {
            return Err(Error::BadAuthData);
        }
        let credential_id = data
            .get(pos..pos + id_len)
            .ok_or(Error::BadAuthData)?
            .to_vec();
        pos += id_len;
        let (key, used) = cbor::decode_prefix(&data[pos..])?;
        pos += used;
        attested = Some(Attested {
            aaguid,
            credential_id,
            public_key: PublicKey::from_cose_value(&key)?,
        });
    }
    if flags & FLAG_ED != 0 {
        let (ext, used) = cbor::decode_prefix(&data[pos..])?;
        if !matches!(ext, Value::Map(_)) {
            return Err(Error::BadAuthData);
        }
        pos += used;
    }
    if pos != data.len() {
        return Err(Error::BadAuthData);
    }
    Ok(AuthData {
        rp_id_hash,
        flags,
        counter,
        attested,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(flags: u8, counter: u32) -> Vec<u8> {
        let mut d = vec![1u8; 32];
        d.push(flags);
        d.extend_from_slice(&counter.to_be_bytes());
        d
    }

    #[test]
    fn assertion_shape() {
        let a = parse(&plain(FLAG_UP | FLAG_UV, 9), false).unwrap();
        assert!(a.user_present() && a.user_verified() && !a.backed_up());
        assert_eq!(a.counter, 9);
        assert!(a.attested.is_none());
    }

    #[test]
    fn refusals() {
        assert!(parse(&[0; 36], false).is_err(), "short");
        assert!(parse(&plain(FLAG_UP, 0), true).is_err(), "AT missing");
        assert!(
            parse(&plain(FLAG_UP | FLAG_AT, 0), false).is_err(),
            "AT in an assertion"
        );
        let mut trailing = plain(FLAG_UP, 0);
        trailing.push(0);
        assert!(parse(&trailing, false).is_err(), "trailing byte");
        let mut ed = plain(FLAG_UP | FLAG_ED, 0);
        ed.push(0x01);
        assert!(parse(&ed, false).is_err(), "extensions must be a map");
        ed.pop();
        ed.push(0xa0);
        assert!(parse(&ed, false).is_ok(), "empty extension map");
    }
}
