//! What the approval store holds (`auth/approvals.json`, format 1).
//!
//! - No secret is stored: the record holds no token or cookie. The nonce is
//!   public material (it goes into the challenge the browser signs) and the
//!   evidence is a signature anyone may check with the public key.
//! - Stored formats are versioned (RL-80): a file with another `format`, an
//!   unknown field, or anything that does not parse is an error (fail
//!   closed), never read as empty. [`migrate`] is the one place a later
//!   format will be read and lifted to the current one; it is tested against
//!   the v1 fixture in this module's tests.

use super::service::ApprovalError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const FORMAT: u32 = 1;

/// Which kind of change a proposal is. Only some classes need Flynn's
/// physical OK (RL-60); [`ChangeClass::needs_owner_ok`] says which.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeClass {
    /// A setting on power equipment (an EG4 charge controller or inverter,
    /// the device hub's `EG4` risk class): needs the physical OK.
    PowerEquipment,
    /// Anything else. Never needs an approval record; `propose` refuses it.
    Ordinary,
}

impl ChangeClass {
    /// The device hub's risk codes (`flynnos_devices::plugin::Risk::as_str`)
    /// known not to touch power equipment. Anything else is unknown.
    pub const ORDINARY_RISK_CODES: [&'static str; 5] = ["R0", "R1", "R2", "R3", "SH"];

    /// Map the device hub's risk code to a class. Fails closed: only the
    /// codes in [`Self::ORDINARY_RISK_CODES`] are ordinary, `EG4` is power
    /// equipment, and any other code (a renamed or new class, a typo, a
    /// different case) is an error, never silently ungated.
    pub fn from_risk_code(code: &str) -> Result<ChangeClass, ApprovalError> {
        if code == "EG4" {
            Ok(ChangeClass::PowerEquipment)
        } else if Self::ORDINARY_RISK_CODES.contains(&code) {
            Ok(ChangeClass::Ordinary)
        } else {
            Err(ApprovalError::UnknownRiskCode)
        }
    }

    pub fn needs_owner_ok(self) -> bool {
        self == ChangeClass::PowerEquipment
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ChangeClass::PowerEquipment => "power_equipment",
            ChangeClass::Ordinary => "ordinary",
        }
    }
}

/// Where a record is in its life.
///
/// `pending` -> `opened` -> `approved` -> `used`; any live state may end in
/// `denied` (Flynn said no, or too many failed signatures) or `expired`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalState {
    Pending,
    Opened,
    Approved,
    Denied,
    Expired,
    Used,
}

impl ApprovalState {
    pub fn as_str(self) -> &'static str {
        match self {
            ApprovalState::Pending => "pending",
            ApprovalState::Opened => "opened",
            ApprovalState::Approved => "approved",
            ApprovalState::Denied => "denied",
            ApprovalState::Expired => "expired",
            ApprovalState::Used => "used",
        }
    }

    /// Still waiting for something (a look, a signature, the executor).
    pub fn is_live(self) -> bool {
        matches!(
            self,
            ApprovalState::Pending | ApprovalState::Opened | ApprovalState::Approved
        )
    }
}

/// Who proposed the change, as the server stamped it from the agent's
/// verified credential (never a name the agent typed).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposedBy {
    /// The agent principal's name (never `flynn`).
    pub agent: String,
    /// The model the server knows the agent session runs.
    pub model: String,
}

/// The written safety case (RL-60): "no case, no approval". Every text
/// field is required and length-capped; at least one citation is needed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SafetyCase {
    /// The device, e.g. "Inverter A".
    pub equipment: String,
    /// The setting, e.g. "battery charge current limit".
    pub setting: String,
    pub old_value: String,
    pub new_value: String,
    /// Why the change is needed.
    pub why: String,
    /// What could go wrong.
    pub hazards: String,
    /// How to put it back.
    pub rollback: String,
    /// Short references (a manual page, a datasheet line, a ticket).
    pub citations: Vec<String>,
}

/// The raw WebAuthn answer that approved a record (FT-317), kept so the
/// signature can be checked again later without trusting this server's
/// word (see [`super::evidence::recheck`]). Binary fields are base64url.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    /// The portal passkey id (the security page's short id).
    pub passkey_id: String,
    /// base64url of the credential id.
    pub credential_id: String,
    /// base64url of the raw `authenticatorData`.
    pub authenticator_data: String,
    /// base64url of the raw `clientDataJSON`.
    pub client_data_json: String,
    /// base64url of the signature.
    pub signature: String,
    /// The approving passkey's algorithm (`es256` or `eddsa`) at approval
    /// time, so the record can be re-checked after that passkey is revoked
    /// or replaced by a recovery link.
    pub alg: String,
    /// base64url of the approving passkey's raw public key at approval time
    /// (public data, as the passkey store keeps it).
    pub public_key: String,
    /// The sign counter in `authenticatorData`.
    pub counter: u32,
    pub rp_id: String,
    /// The exact origin the relying party expected.
    pub origin: String,
    /// When the server verified it.
    pub verified_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    /// Random 128 bits as hex, in four dot-separated groups of eight
    /// (`3f9c2a77.1b2c3d4e.5f6a7b8c.9d0e1f2a`): see [`super::service::new_id`].
    pub id: String,
    pub created_ms: i64,
    pub proposed_by: ProposedBy,
    pub class: ChangeClass,
    /// Lowercase hex SHA-256 of the canonical action bytes: the plan digest
    /// the executor will run (see [`super::plan_hash`]).
    pub plan_hash: String,
    /// The canonical plan text itself (the bytes `plan_hash` is the SHA-256
    /// of: TRON's `{"device_ops": [...]}` JCS text, at most
    /// [`super::MAX_PLAN_BYTES`]). The page shows the operations parsed from
    /// it, so Flynn sees the exact change he signs, not only the agent's
    /// words. [`super::recheck`] and [`super::consume`] check it still
    /// hashes to `plan_hash`.
    pub plan: String,
    /// One line the page can show.
    pub summary: String,
    pub case: SafetyCase,
    pub state: ApprovalState,
    pub opened_ms: Option<i64>,
    /// The first instant the record is no longer good for its current step:
    /// `created + PENDING_TTL_MS` while pending, `opened + OPENED_TTL_MS`
    /// once opened, `approved + APPROVED_TTL_MS` once approved.
    pub expires_ms: i64,
    /// 32 random bytes as hex, made when opened; the challenge is derived
    /// from it and the plan hash.
    pub nonce: Option<String>,
    /// Failed signatures so far; at [`super::MAX_APPROVE_TRIES`] the record
    /// is denied.
    pub failures: u32,
    pub approved_ms: Option<i64>,
    /// When it was denied, expired or used.
    pub closed_ms: Option<i64>,
    pub evidence: Option<Evidence>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalBook {
    pub format: u32,
    /// Bumped by the store on every write.
    pub generation: u64,
    pub records: Vec<Approval>,
}

impl Default for ApprovalBook {
    fn default() -> Self {
        ApprovalBook {
            format: FORMAT,
            generation: 0,
            records: Vec::new(),
        }
    }
}

/// Read a stored book of any known format and lift it to [`FORMAT`]. Only
/// format 1 exists; every other value (and a missing one) is refused. A
/// future format 2 adds an arm here that rewrites the v1 value, plus a
/// second fixture.
pub fn migrate(v: Value) -> Result<ApprovalBook, String> {
    let format = v.get("format").and_then(Value::as_u64);
    match format {
        Some(1) => {
            let b: ApprovalBook = serde_json::from_value(v).map_err(|e| e.to_string())?;
            b.check()?;
            Ok(b)
        }
        Some(n) => Err(format!("approval store format {n} is not {FORMAT}")),
        None => Err("approval store has no format".into()),
    }
}

impl ApprovalBook {
    pub fn from_json(text: &str) -> Result<ApprovalBook, String> {
        let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        migrate(v)
    }

    pub fn to_json(&self) -> Vec<u8> {
        let mut b = serde_json::to_vec_pretty(self).expect("approval book serialises");
        b.push(b'\n');
        b
    }

    pub fn get(&self, id: &str) -> Option<&Approval> {
        self.records.iter().find(|r| r.id == id)
    }

    /// Rules a stored file must keep, checked on every load: a record whose
    /// proposer is Flynn, or whose id repeats, is damage (fail closed).
    fn check(&self) -> Result<(), String> {
        for (i, r) in self.records.iter().enumerate() {
            if crate::client::is_human_name(r.proposed_by.agent.trim())
                || crate::client::is_human_name(r.proposed_by.model.trim())
            {
                return Err(format!("approval {i} names the owner as its proposer"));
            }
            if self.records[..i].iter().any(|o| o.id == r.id) {
                return Err(format!("approval {i} repeats an id"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A format-1 file as written by the first release. Never edit this
    /// literal; a new format adds a migration and a second fixture.
    pub const V1_FIXTURE: &str = r#"{
  "format": 1,
  "generation": 3,
  "records": [
    {
      "id": "0a0b0c0d.0e0f1011.12131415.16171819",
      "created_ms": 1000,
      "proposed_by": {"agent": "code", "model": "test-model-1"},
      "class": "power_equipment",
      "plan_hash": "c1b1692dce17d5a5514c8295d02fc1e7a1b44353c32f18491aacce7b4e4ca6e4",
      "plan": "{\"device_ops\":[{\"action\":\"set\",\"args\":{\"from\":40,\"setting\":\"charge_current_limit\",\"to\":30},\"device\":\"inverter-a\",\"op\":\"device\",\"why\":\"battery runs warm\"}]}",
      "summary": "Set Inverter A charge current from 40 A to 30 A",
      "case": {
        "equipment": "Inverter A",
        "setting": "charge current limit",
        "old_value": "40 A",
        "new_value": "30 A",
        "why": "the battery runs warm in the afternoon",
        "hazards": "slower charging on cloudy days",
        "rollback": "set it back to 40 A",
        "citations": ["manual p. 12", "FT-1"]
      },
      "state": "used",
      "opened_ms": 2000,
      "expires_ms": 300000,
      "nonce": "2222222222222222222222222222222222222222222222222222222222222222",
      "failures": 1,
      "approved_ms": 3000,
      "closed_ms": 4000,
      "evidence": {
        "passkey_id": "a1b2c3d4e5f6",
        "credential_id": "AAECAwQFBgcICQoLDA0ODw",
        "authenticator_data": "AQID",
        "client_data_json": "BAUG",
        "signature": "BwgJ",
        "alg": "eddsa",
        "public_key": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8",
        "counter": 7,
        "rp_id": "portal.example.test",
        "origin": "https://portal.example.test",
        "verified_ms": 3000
      }
    },
    {
      "id": "1a1b1c1d.1e1f2021.22232425.26272829",
      "created_ms": 5000,
      "proposed_by": {"agent": "remote-claude", "model": "test-model-2"},
      "class": "power_equipment",
      "plan_hash": "9969cb3cb0c495ab0dd25fc5dc4a10c01cd4c74b6b19ec213e8cd15902204498",
      "plan": "{\"device_ops\":[{\"action\":\"turn_off\",\"device\":\"charger-b\",\"op\":\"device\",\"why\":\"w\"}]}",
      "summary": "Turn Charger B off",
      "case": {
        "equipment": "Charger B", "setting": "output", "old_value": "on",
        "new_value": "off", "why": "w", "hazards": "h", "rollback": "r",
        "citations": ["c"]
      },
      "state": "pending",
      "opened_ms": null,
      "expires_ms": 3605000,
      "nonce": null,
      "failures": 0,
      "approved_ms": null,
      "closed_ms": null,
      "evidence": null
    }
  ]
}"#;

    #[test]
    fn reads_the_v1_fixture_and_round_trips() {
        let b = ApprovalBook::from_json(V1_FIXTURE).unwrap();
        assert_eq!(b.generation, 3);
        assert_eq!(b.records.len(), 2);
        assert_eq!(b.records[0].state, ApprovalState::Used);
        assert_eq!(b.records[0].evidence.as_ref().unwrap().counter, 7);
        assert_eq!(b.records[1].class, ChangeClass::PowerEquipment);
        for r in &b.records {
            assert_eq!(super::super::plan_hash(r.plan.as_bytes()), r.plan_hash);
        }
        let again = ApprovalBook::from_json(std::str::from_utf8(&b.to_json()).unwrap()).unwrap();
        assert_eq!(again, b);
    }

    #[test]
    fn unknown_format_truncated_file_and_unknown_field_fail_closed() {
        let v2 = V1_FIXTURE.replace("\"format\": 1", "\"format\": 2");
        assert!(ApprovalBook::from_json(&v2).is_err(), "unknown format");
        let none = V1_FIXTURE.replace("\"format\": 1,", "");
        assert!(ApprovalBook::from_json(&none).is_err(), "no format");
        let cut = &V1_FIXTURE[..V1_FIXTURE.len() / 2];
        assert!(ApprovalBook::from_json(cut).is_err(), "truncated");
        assert!(ApprovalBook::from_json("").is_err(), "empty");
        assert!(ApprovalBook::from_json("{}").is_err());
        let top = V1_FIXTURE.replace("\"generation\": 3", "\"generation\": 3, \"x\": 1");
        assert!(ApprovalBook::from_json(&top).is_err(), "unknown top field");
        let rec = V1_FIXTURE.replace("\"failures\": 0", "\"failures\": 0, \"token\": \"t\"");
        assert!(
            ApprovalBook::from_json(&rec).is_err(),
            "unknown record field"
        );
        let case = V1_FIXTURE.replace("\"why\": \"w\"", "\"why\": \"w\", \"extra\": \"e\"");
        assert!(
            ApprovalBook::from_json(&case).is_err(),
            "unknown case field"
        );
        let ev = V1_FIXTURE.replace("\"counter\": 7", "\"counter\": 7, \"x\": 0");
        assert!(
            ApprovalBook::from_json(&ev).is_err(),
            "unknown evidence field"
        );
        let state = V1_FIXTURE.replace("\"state\": \"pending\"", "\"state\": \"maybe\"");
        assert!(ApprovalBook::from_json(&state).is_err(), "unknown state");
    }

    #[test]
    fn a_stored_flynn_proposer_or_repeated_id_fails_closed() {
        let flynn = V1_FIXTURE.replace("\"agent\": \"code\"", "\"agent\": \"Flynn\"");
        assert!(ApprovalBook::from_json(&flynn).is_err());
        let twin = V1_FIXTURE.replace(
            "1a1b1c1d.1e1f2021.22232425.26272829",
            "0a0b0c0d.0e0f1011.12131415.16171819",
        );
        assert!(ApprovalBook::from_json(&twin).is_err());
    }

    #[test]
    fn evidence_without_the_key_fails_closed() {
        for field in [
            "\"alg\": \"eddsa\",",
            "\"public_key\": \"AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8\",",
        ] {
            assert!(V1_FIXTURE.contains(field), "{field}");
            let cut = V1_FIXTURE.replace(field, "");
            assert!(ApprovalBook::from_json(&cut).is_err(), "no {field}");
        }
    }

    #[test]
    fn a_record_without_its_plan_fails_closed() {
        let field = r#""plan": "{\"device_ops\":[{\"action\":\"turn_off\",\"device\":\"charger-b\",\"op\":\"device\",\"why\":\"w\"}]}","#;
        assert!(V1_FIXTURE.contains(field), "{field}");
        let cut = V1_FIXTURE.replace(field, "");
        assert!(ApprovalBook::from_json(&cut).is_err(), "no plan");
        let null = V1_FIXTURE.replace(field, "\"plan\": null,");
        assert!(ApprovalBook::from_json(&null).is_err(), "null plan");
    }

    #[test]
    fn classes() {
        assert_eq!(
            ChangeClass::from_risk_code("EG4"),
            Ok(ChangeClass::PowerEquipment)
        );
        for c in ["R0", "R1", "R2", "R3", "SH"] {
            assert_eq!(
                ChangeClass::from_risk_code(c),
                Ok(ChangeClass::Ordinary),
                "{c}"
            );
        }
        // fail closed: an unknown, renamed, miscased or empty code is never
        // silently ordinary
        for c in ["eg4", "EG5", "EcoFlow", "BATT", "R4", "sh", " R0", ""] {
            assert_eq!(
                ChangeClass::from_risk_code(c),
                Err(ApprovalError::UnknownRiskCode),
                "{c}"
            );
        }
        assert!(ChangeClass::PowerEquipment.needs_owner_ok());
        assert!(!ChangeClass::Ordinary.needs_owner_ok());
    }
}
