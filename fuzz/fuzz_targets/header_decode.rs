//! DISC header and record decoding.
//!
//! Raw bytes go straight into `Header::decode` and `Record::decode`. Whatever
//! they accept must be canonical: encoding it again gives back the very same
//! bytes. The structure-aware half builds a header byte by byte from fields
//! (so the fuzzer reaches the flag, label and basis rules at once) and checks
//! the same thing.
#![no_main]

use arbitrary::Arbitrary;
use disc::{BASE_LEN, BASIS_LEN, Header, Record};
use disc_sha256::Sha256Digest;
use libfuzzer_sys::fuzz_target;

#[derive(Arbitrary, Debug)]
struct Fields {
    version_ok: bool,
    seq: u64,
    epoch: u16,
    t: i64,
    kind: u16,
    sv: u16,
    stream: u64,
    sver: u32,
    label: u8,
    flags: u8,
    plen: u16,
    phash: [u8; 32],
    prev: [u8; 32],
    basis: [u8; 32],
    payload: Vec<u8>,
    cut: Option<u8>,
}

impl Fields {
    fn bytes(&self) -> Vec<u8> {
        let mut o = vec![if self.version_ok { 1 } else { 2 }];
        o.extend(self.seq.to_be_bytes());
        o.extend(self.epoch.to_be_bytes());
        o.extend(self.t.to_be_bytes());
        o.extend(self.kind.to_be_bytes());
        o.extend(self.sv.to_be_bytes());
        o.extend(self.stream.to_be_bytes());
        o.extend(self.sver.to_be_bytes());
        o.push(self.label);
        o.push(self.flags);
        o.extend(u32::from(self.plen).to_be_bytes());
        o.extend(self.phash);
        o.extend(self.prev);
        o.extend(self.basis);
        o.extend(&self.payload);
        if let Some(c) = self.cut {
            o.truncate(o.len().saturating_sub(usize::from(c)));
        }
        o
    }
}

#[derive(Arbitrary, Debug)]
enum Input {
    Raw(Vec<u8>),
    Fields(Fields),
}

fn check(b: &[u8]) {
    if let Ok((h, n)) = Header::decode(b) {
        assert!(n == BASE_LEN || n == BASE_LEN + BASIS_LEN);
        assert!(n <= b.len());
        assert_eq!(h.basis.is_some(), n == BASE_LEN + BASIS_LEN);
        assert_eq!(h.encode().expect("a decoded header encodes"), &b[..n]);
        h.chain_hash(&Sha256Digest)
            .expect("a decoded header hashes");
    }
    if let Ok((r, n)) = Record::decode(b) {
        assert!(n <= b.len());
        assert_eq!(r.header.plen as usize, r.payload.len());
        assert_eq!(r.encode().expect("a decoded record encodes"), &b[..n]);
    }
}

fuzz_target!(|input: Input| match input {
    Input::Raw(b) => check(&b),
    Input::Fields(f) => check(&f.bytes()),
});
