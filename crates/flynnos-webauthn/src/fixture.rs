//! Replay fixtures: one JSON file per recorded ceremony, so a real device's
//! answer (iPhone Safari, Mac Chrome with iCloud Keychain, a Chromebook) is
//! captured once and checked in CI forever.
//!
//! Format `flynnos-webauthn-fixture`, `format: 1`. All binary fields are
//! base64url without padding. Fields:
//!
//! - `format` (1), `name`, `device` (free text, e.g. "iphone-safari"),
//!   `rp_id`, `origin`
//! - `kind`: `"registration"` or `"assertion"`
//! - `challenge`: the 32 challenge bytes the server issued
//! - `binding` (default ""), `now_ms` (default 0): the replay clock; the
//!   challenge is issued at `now_ms`
//! - `client_data_json`
//! - registration: `attestation_object`
//! - assertion: `credential_id`, `authenticator_data`, `signature`,
//!   `public_key` (`{"alg":"es256"|"eddsa","key":<raw key bytes>}`, from the
//!   registration's verified result) and `stored_counter` (default 0)
//! - `expect`: `"ok"` or an [`Error::code`] such as `"counter_regressed"`
//!
//! Real fixtures must hold only a throwaway test passkey made for this
//! purpose (never Flynn's own), and go in `tests/fixtures/`; the test
//! `replays_recorded_fixtures` runs every `*.json` there and fails if there
//! are none. The committed `synthetic-*.json` files were made by the software
//! authenticator (`cargo run -p flynnos-webauthn --features test-util --example
//! record_synthetic -- crates/flynnos-webauthn/tests/fixtures`); they are not
//! device recordings. A change of the
//! format bumps `format` and ships a migration of the old files (RL-80).

use crate::b64;
use crate::challenge::{ChallengeBook, Purpose};
use crate::error::Error;
use crate::key::PublicKey;
use crate::verify::{
    AssertionInput, RegistrationInput, RelyingParty, StoredCredential, verify_assertion,
    verify_registration,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const FORMAT: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredKey {
    pub alg: String,
    pub key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Fixture {
    pub format: u32,
    pub name: String,
    #[serde(default)]
    pub device: String,
    pub rp_id: String,
    pub origin: String,
    pub kind: String,
    pub challenge: String,
    #[serde(default)]
    pub binding: String,
    #[serde(default)]
    pub now_ms: i64,
    pub client_data_json: String,
    #[serde(default)]
    pub attestation_object: Option<String>,
    #[serde(default)]
    pub credential_id: Option<String>,
    #[serde(default)]
    pub authenticator_data: Option<String>,
    #[serde(default)]
    pub signature: Option<String>,
    #[serde(default)]
    pub public_key: Option<StoredKey>,
    #[serde(default)]
    pub stored_counter: u32,
    pub expect: String,
}

impl Fixture {
    pub fn from_json(text: &str) -> Result<Fixture, String> {
        let f: Fixture = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if f.format != FORMAT {
            return Err(format!("fixture format {} is not {FORMAT}", f.format));
        }
        Ok(f)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).expect("a fixture serialises")
    }
}

fn field(v: &Option<String>, name: &str) -> Result<Vec<u8>, String> {
    let s = v.as_deref().ok_or(format!("{name}: missing"))?;
    b64::decode(s).ok_or(format!("{name}: not base64url"))
}

/// The id the replayed challenge is issued under.
const REPLAY_ID: [u8; 16] = [0xaa; 16];

/// Run the fixture through the verifier and return the outcome code
/// (`"ok"` or an error code). `Err` means the fixture itself is malformed.
pub fn outcome(f: &Fixture) -> Result<String, String> {
    let rp = RelyingParty::new(&f.rp_id, &f.origin).map_err(|e| format!("config: {e}"))?;
    let challenge = b64::decode(&f.challenge).ok_or("challenge: not base64url")?;
    let challenge: [u8; 32] = challenge
        .try_into()
        .map_err(|_| "challenge: not 32 bytes")?;
    let mut random = [0u8; 48];
    random[..16].copy_from_slice(&REPLAY_ID);
    random[16..].copy_from_slice(&challenge);
    let mut book = ChallengeBook::default();
    let client = b64::decode(&f.client_data_json).ok_or("client_data_json: not base64url")?;
    let result: Result<(), Error> = match f.kind.as_str() {
        "registration" => {
            let issued = book.issue(&random, Purpose::Register, &f.binding, f.now_ms);
            let att = field(&f.attestation_object, "attestation_object")?;
            verify_registration(
                &rp,
                &mut book,
                f.now_ms,
                &RegistrationInput {
                    challenge_id: &issued.id,
                    binding: &f.binding,
                    client_data_json: &client,
                    attestation_object: &att,
                },
            )
            .map(|_| ())
        }
        "assertion" => {
            let issued = book.issue(&random, Purpose::SignIn, &f.binding, f.now_ms);
            let cred = field(&f.credential_id, "credential_id")?;
            let auth = field(&f.authenticator_data, "authenticator_data")?;
            let sig = field(&f.signature, "signature")?;
            let k = f.public_key.as_ref().ok_or("public_key: missing")?;
            let kb = b64::decode(&k.key).ok_or("public_key.key: not base64url")?;
            let key =
                PublicKey::from_stored(&k.alg, &kb).map_err(|e| format!("public_key: {e}"))?;
            verify_assertion(
                &rp,
                &mut book,
                f.now_ms,
                &AssertionInput {
                    challenge_id: &issued.id,
                    purpose: Purpose::SignIn,
                    binding: &f.binding,
                    credential_id: &cred,
                    authenticator_data: &auth,
                    client_data_json: &client,
                    signature: &sig,
                },
                &StoredCredential {
                    credential_id: &cred,
                    public_key: &key,
                    counter: f.stored_counter,
                },
            )
            .map(|_| ())
        }
        other => return Err(format!("kind: {other:?} is not registration or assertion")),
    };
    Ok(match result {
        Ok(()) => "ok".to_string(),
        Err(e) => e.code().to_string(),
    })
}

/// Replay and compare with `expect`.
pub fn replay(f: &Fixture) -> Result<(), String> {
    let got = outcome(f)?;
    if got == f.expect {
        Ok(())
    } else {
        Err(format!("{}: expected {}, got {got}", f.name, f.expect))
    }
}

/// Every `*.json` in `dir`, sorted by file name. A missing or unreadable
/// directory is an error (a replay test must never pass on nothing).
pub fn load_dir(dir: &Path) -> Result<Vec<Fixture>, String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut paths: Vec<_> = rd
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    paths
        .iter()
        .map(|p| {
            let text = std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?;
            Fixture::from_json(&text).map_err(|e| format!("{}: {e}", p.display()))
        })
        .collect()
}
