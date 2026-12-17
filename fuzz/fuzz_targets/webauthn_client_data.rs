//! clientDataJSON parsing and base64url decoding.
//!
//! Arbitrary bytes must never panic the parser. What the base64url decoder
//! accepts must encode back to exactly the same text (one encoding per value).
#![no_main]

use flynnos_webauthn::{b64, client_data};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = client_data::parse(data);
    if let Ok(s) = std::str::from_utf8(data)
        && let Some(bytes) = b64::decode(s)
    {
        assert_eq!(b64::encode(&bytes), s);
    }
});
