//! clientDataJSON: parsed with serde_json into a fixed struct (a repeated
//! field is an error; unknown fields are ignored, as the spec asks), after a
//! size cap. The raw bytes are what gets hashed; the parsed form is only read.

use crate::error::Error;
use serde::Deserialize;

/// clientDataJSON is a few hundred bytes; 4 KiB is generous.
pub const MAX_LEN: usize = 4096;

#[derive(Debug, Deserialize)]
pub struct ClientData {
    #[serde(rename = "type")]
    pub kind: String,
    /// base64url of the challenge bytes.
    pub challenge: String,
    pub origin: String,
    #[serde(rename = "crossOrigin", default)]
    pub cross_origin: Option<bool>,
    #[serde(rename = "topOrigin", default)]
    pub top_origin: Option<String>,
}

pub fn parse(raw: &[u8]) -> Result<ClientData, Error> {
    if raw.len() > MAX_LEN {
        return Err(Error::BadClientData);
    }
    serde_json::from_slice(raw).map_err(|_| Error::BadClientData)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_ignores_unknown() {
        let c = parse(
            br#"{"type":"webauthn.get","challenge":"AAAA","origin":"https://x.test","other":[1]}"#,
        )
        .unwrap();
        assert_eq!(c.kind, "webauthn.get");
        assert_eq!(c.cross_origin, None);
    }

    #[test]
    fn refuses_junk() {
        assert!(parse(b"").is_err());
        assert!(parse(b"[]").is_err());
        assert!(
            parse(br#"{"type":"a","challenge":"b"}"#).is_err(),
            "no origin"
        );
        assert!(
            parse(br#"{"type":"a","type":"b","challenge":"c","origin":"d"}"#).is_err(),
            "duplicate field"
        );
        assert!(parse(&vec![b' '; MAX_LEN + 1]).is_err());
    }
}
