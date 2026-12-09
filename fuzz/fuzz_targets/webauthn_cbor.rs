//! WebAuthn CBOR and attestation parsing.
//!
//! Raw bytes go into the CBOR decoder, the authenticatorData parser (both
//! shapes) and the COSE key parser. None may panic; a value the decoder
//! accepts must use no more bytes than it was given.
#![no_main]

use flynnos_webauthn::{authdata, cbor, key::PublicKey};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if let Ok((_, used)) = cbor::decode_prefix(data) {
        assert!(used <= data.len());
    }
    let _ = cbor::decode(data);
    let _ = authdata::parse(data, true);
    let _ = authdata::parse(data, false);
    let _ = PublicKey::from_cose(data);
});
