//! What the Portal sign-in store holds (`auth/portal.json`, format 1).
//!
//! - Secrets (session cookies, enrol links) appear only as SHA-256 hashes.
//! - A passkey's public key is not secret; its credential id is stored as
//!   base64url text.
//! - Stored formats are versioned (RL-80): a file with another `format` is an
//!   error (fail closed), never read as empty. A change of format ships a
//!   migration tested against the fixture in this module's tests.

use serde::{Deserialize, Serialize};

pub const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Passkey {
    /// Short random id shown on the security page and used to revoke.
    pub id: String,
    /// base64url of the credential id.
    pub credential_id: String,
    /// `es256` or `eddsa`.
    pub alg: String,
    /// base64url of the raw public key bytes.
    pub key: String,
    /// Last signature counter seen (0 for authenticators that do not count).
    pub counter: u32,
    pub created: i64,
    pub last_used: Option<i64>,
    pub label: String,
    pub backup_eligible: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Session {
    /// Short random id for the security page (not the cookie).
    pub id: String,
    /// Hex SHA-256 of the cookie value.
    pub hash: String,
    pub passkey_id: String,
    pub created: i64,
    pub last_seen: i64,
    /// The address that signed in (for the security page only).
    pub source: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    /// The very first passkey: valid only while none exists.
    First,
    /// A way back in after losing every passkey (or a new device): signs out
    /// every other session when used.
    Recovery,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrolLink {
    /// Hex SHA-256 of the link secret.
    pub hash: String,
    pub kind: LinkKind,
    pub created: i64,
    pub expires: i64,
    /// Failed enrol attempts; the link dies at [`super::MAX_LINK_TRIES`].
    pub tries: u32,
    /// Recovery links: when used, remove every passkey that existed before.
    /// Added after the first v1 files existed: a file without it reads as
    /// true (the safe default), so no migration is needed.
    #[serde(default = "default_true")]
    pub revoke_other_passkeys: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortalState {
    pub format: u32,
    /// Bumped by the store on every write.
    pub generation: u64,
    pub passkeys: Vec<Passkey>,
    pub sessions: Vec<Session>,
    pub enrol_links: Vec<EnrolLink>,
}

impl Default for PortalState {
    fn default() -> Self {
        PortalState {
            format: FORMAT,
            generation: 0,
            passkeys: Vec::new(),
            sessions: Vec::new(),
            enrol_links: Vec::new(),
        }
    }
}

impl PortalState {
    pub fn from_json(text: &str) -> Result<PortalState, String> {
        let s: PortalState = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if s.format != FORMAT {
            return Err(format!("portal store format {} is not {FORMAT}", s.format));
        }
        Ok(s)
    }

    pub fn to_json(&self) -> Vec<u8> {
        let mut b = serde_json::to_vec_pretty(self).expect("portal state serialises");
        b.push(b'\n');
        b
    }

    pub fn passkey(&self, id: &str) -> Option<&Passkey> {
        self.passkeys.iter().find(|p| p.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A format-1 file as written by the first release. Never edit this
    /// literal; a new format adds a migration and a second fixture.
    pub const V1_FIXTURE: &str = r#"{
  "format": 1,
  "generation": 4,
  "passkeys": [
    {"id": "a1b2c3d4e5f6", "credential_id": "AAECAwQFBgcICQoLDA0ODw", "alg": "eddsa",
     "key": "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE", "counter": 0, "created": 1000,
     "last_used": 2000, "label": "test phone", "backup_eligible": true}
  ],
  "sessions": [
    {"id": "0a0b0c0d0e0f", "hash": "00", "passkey_id": "a1b2c3d4e5f6", "created": 1000,
     "last_seen": 2000, "source": "192.0.2.1"}
  ],
  "enrol_links": [
    {"hash": "11", "kind": "recovery", "created": 1000, "expires": 2000, "tries": 1}
  ]
}"#;

    #[test]
    fn reads_the_v1_fixture_and_round_trips() {
        let s = PortalState::from_json(V1_FIXTURE).unwrap();
        assert_eq!(s.generation, 4);
        assert_eq!(s.passkeys[0].label, "test phone");
        assert_eq!(s.enrol_links[0].kind, LinkKind::Recovery);
        assert!(
            s.enrol_links[0].revoke_other_passkeys,
            "a v1 file without the field reads as true"
        );
        let again = PortalState::from_json(std::str::from_utf8(&s.to_json()).unwrap()).unwrap();
        assert_eq!(again, s);
    }

    #[test]
    fn other_formats_and_junk_are_refused() {
        let v2 = V1_FIXTURE.replace("\"format\": 1", "\"format\": 2");
        assert!(PortalState::from_json(&v2).is_err());
        assert!(PortalState::from_json("").is_err());
        assert!(PortalState::from_json("{}").is_err());
        let extra = V1_FIXTURE.replace("\"generation\": 4", "\"generation\": 4, \"x\": 1");
        assert!(PortalState::from_json(&extra).is_err());
    }
}
