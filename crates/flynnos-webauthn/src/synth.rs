//! A software authenticator for tests (synthetic data only, known keys).
//! It builds valid ceremonies by default; public fields let a test break
//! exactly one thing. Not for production use: it lives behind the
//! `test-util` feature.

use crate::authdata::{FLAG_AT, FLAG_BE, FLAG_BS, FLAG_UP, FLAG_UV};
use crate::b64;
use crate::key::PublicKey;
use crate::verify::RelyingParty;
use ring::digest::{SHA256, digest};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair};

enum Secret {
    Es(Box<EcdsaKeyPair>),
    Ed(Box<Ed25519KeyPair>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fmt {
    None,
    SelfPacked,
    /// `packed` with a (fake) certificate chain: must be refused.
    PackedX5c,
}

pub struct Registration {
    pub client_data_json: Vec<u8>,
    pub attestation_object: Vec<u8>,
}

pub struct Assertion {
    pub credential_id: Vec<u8>,
    pub authenticator_data: Vec<u8>,
    pub client_data_json: Vec<u8>,
    pub signature: Vec<u8>,
}

pub struct Authenticator {
    secret: Secret,
    pub credential_id: Vec<u8>,
    /// Counting authenticators add one per assertion; synced passkeys do not.
    pub counts: bool,
    pub counter: u32,
    pub up: bool,
    pub uv: bool,
    pub backup_eligible: bool,
    pub backed_up: bool,
    /// Break one thing: say the origin is this, or hash this RP ID.
    pub origin_override: Option<String>,
    pub rp_id_override: Option<String>,
    pub type_override: Option<String>,
    /// Claim the ceremony ran in a cross-origin frame.
    pub cross_origin: bool,
    /// Sign with a different key than the one registered.
    pub sign_with_other_key: bool,
}

// minimal CBOR writer
fn head(major: u8, n: u64) -> Vec<u8> {
    let m = major << 5;
    if n < 24 {
        vec![m | n as u8]
    } else if n < 256 {
        vec![m | 24, n as u8]
    } else if n < 65536 {
        let mut v = vec![m | 25];
        v.extend_from_slice(&(n as u16).to_be_bytes());
        v
    } else {
        let mut v = vec![m | 26];
        v.extend_from_slice(&(n as u32).to_be_bytes());
        v
    }
}
fn int(i: i64) -> Vec<u8> {
    if i >= 0 {
        head(0, i as u64)
    } else {
        head(1, (-1 - i) as u64)
    }
}
fn bytes(b: &[u8]) -> Vec<u8> {
    let mut v = head(2, b.len() as u64);
    v.extend_from_slice(b);
    v
}
fn text(t: &str) -> Vec<u8> {
    let mut v = head(3, t.len() as u64);
    v.extend_from_slice(t.as_bytes());
    v
}
fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

fn sha(d: &[u8]) -> Vec<u8> {
    digest(&SHA256, d).as_ref().to_vec()
}

impl Authenticator {
    fn base(secret: Secret, credential_id: Vec<u8>) -> Authenticator {
        Authenticator {
            secret,
            credential_id,
            counts: true,
            counter: 0,
            up: true,
            uv: true,
            backup_eligible: false,
            backed_up: false,
            origin_override: None,
            rp_id_override: None,
            type_override: None,
            cross_origin: false,
            sign_with_other_key: false,
        }
    }

    /// A P-256 key (random each time; the tests never need it to repeat).
    pub fn es256(credential_id: &[u8]) -> Authenticator {
        let rng = SystemRandom::new();
        let doc = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng)
            .expect("key generation");
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, doc.as_ref(), &rng)
            .expect("generated key loads");
        Self::base(Secret::Es(Box::new(kp)), credential_id.to_vec())
    }

    /// An Ed25519 key from a fixed seed byte (the same seed gives the same key).
    pub fn ed25519(seed: u8, credential_id: &[u8]) -> Authenticator {
        let kp = Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).expect("32-byte seed");
        Self::base(Secret::Ed(Box::new(kp)), credential_id.to_vec())
    }

    pub fn public_key(&self) -> PublicKey {
        match &self.secret {
            Secret::Es(k) => PublicKey::Es256(k.public_key().as_ref().try_into().unwrap()),
            Secret::Ed(k) => PublicKey::Ed25519(k.public_key().as_ref().try_into().unwrap()),
        }
    }

    fn cose(&self) -> Vec<u8> {
        match self.public_key() {
            PublicKey::Es256(k) => cat(&[
                head(5, 5),
                int(1),
                int(2),
                int(3),
                int(-7),
                int(-1),
                int(1),
                int(-2),
                bytes(&k[1..33]),
                int(-3),
                bytes(&k[33..]),
            ]),
            PublicKey::Ed25519(k) => cat(&[
                head(5, 4),
                int(1),
                int(1),
                int(3),
                int(-8),
                int(-1),
                int(6),
                int(-2),
                bytes(&k),
            ]),
        }
    }

    fn sign(&self, msg: &[u8]) -> Vec<u8> {
        if self.sign_with_other_key {
            let other = Ed25519KeyPair::from_seed_unchecked(&[0xee; 32]).unwrap();
            return other.sign(msg).as_ref().to_vec();
        }
        match &self.secret {
            Secret::Es(k) => k
                .sign(&SystemRandom::new(), msg)
                .expect("signing")
                .as_ref()
                .to_vec(),
            Secret::Ed(k) => k.sign(msg).as_ref().to_vec(),
        }
    }

    fn flags(&self, extra: u8) -> u8 {
        let mut f = extra;
        if self.up {
            f |= FLAG_UP;
        }
        if self.uv {
            f |= FLAG_UV;
        }
        if self.backup_eligible {
            f |= FLAG_BE;
        }
        if self.backed_up {
            f |= FLAG_BS;
        }
        f
    }

    fn rp_hash(&self, rp: &RelyingParty) -> Vec<u8> {
        sha(self
            .rp_id_override
            .as_deref()
            .unwrap_or(rp.rp_id())
            .as_bytes())
    }

    fn client_data(&self, rp: &RelyingParty, kind: &str, challenge: &[u8]) -> Vec<u8> {
        format!(
            r#"{{"type":"{}","challenge":"{}","origin":"{}","crossOrigin":{}}}"#,
            self.type_override.as_deref().unwrap_or(kind),
            b64::encode(challenge),
            self.origin_override.as_deref().unwrap_or(rp.origin()),
            self.cross_origin,
        )
        .into_bytes()
    }

    pub fn register(&self, rp: &RelyingParty, challenge: &[u8], fmt: Fmt) -> Registration {
        let client = self.client_data(rp, "webauthn.create", challenge);
        let mut auth = self.rp_hash(rp);
        auth.push(self.flags(FLAG_AT));
        auth.extend_from_slice(&self.counter.to_be_bytes());
        auth.extend_from_slice(&[0x5a; 16]);
        auth.extend_from_slice(&(self.credential_id.len() as u16).to_be_bytes());
        auth.extend_from_slice(&self.credential_id);
        auth.extend_from_slice(&self.cose());
        let stmt = match fmt {
            Fmt::None => head(5, 0),
            Fmt::SelfPacked | Fmt::PackedX5c => {
                let mut msg = auth.clone();
                msg.extend_from_slice(&sha(&client));
                let alg = self.public_key().cose_alg();
                let mut parts = vec![
                    head(5, if fmt == Fmt::PackedX5c { 3 } else { 2 }),
                    text("alg"),
                    int(alg),
                    text("sig"),
                    bytes(&self.sign(&msg)),
                ];
                if fmt == Fmt::PackedX5c {
                    parts.extend([text("x5c"), head(4, 1), bytes(&[1, 2, 3])]);
                }
                cat(&parts)
            }
        };
        let fmt_name = if fmt == Fmt::None { "none" } else { "packed" };
        let attestation_object = cat(&[
            head(5, 3),
            text("fmt"),
            text(fmt_name),
            text("attStmt"),
            stmt,
            text("authData"),
            bytes(&auth),
        ]);
        Registration {
            client_data_json: client,
            attestation_object,
        }
    }

    pub fn assert(&mut self, rp: &RelyingParty, challenge: &[u8]) -> Assertion {
        if self.counts {
            self.counter += 1;
        }
        let client = self.client_data(rp, "webauthn.get", challenge);
        let mut auth = self.rp_hash(rp);
        auth.push(self.flags(0));
        auth.extend_from_slice(&self.counter.to_be_bytes());
        let mut msg = auth.clone();
        msg.extend_from_slice(&sha(&client));
        Assertion {
            credential_id: self.credential_id.clone(),
            authenticator_data: auth,
            client_data_json: client,
            signature: self.sign(&msg),
        }
    }
}
