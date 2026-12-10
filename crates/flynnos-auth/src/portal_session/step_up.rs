//! A fresh passkey check that approves one action as Flynn (FT-466, RL-55).
//!
//! A Portal session is a person (role `human`), never the owner. For two
//! actions Flynn's decision lets a fresh passkey check count as the owner:
//! confirming a card in the Review stack and undoing an agent's change. The
//! check is a step-up, made for exactly one action:
//!
//! 1. [`super::Portal::begin_step_up`] issues a challenge bound to the
//!    session **and** the action's digest (the op, its targets and the plan
//!    digest; TRON computes it). The challenge bytes themselves commit to the
//!    digest: they are `SHA-256(tag || random || digest)`, so the signed
//!    `clientDataJSON` names this action and no other.
//! 2. The browser asks for the passkey with user verification required (the
//!    verifier refuses an assertion without UV) and only the passkey this
//!    session signed in with is offered.
//! 3. [`super::Portal::finish_step_up`] checks the assertion against that
//!    challenge. The challenge book is the nonce store: the entry is removed
//!    on the first try, so a replay finds nothing; it lives
//!    [`STEP_UP_TTL_MS`], so a stale answer is refused; its binding names the
//!    action, so an answer for action A cannot approve action B.
//!
//! The result is a [`StepUp`]: not `Clone`, fields private, made only here.
//! The command runner turns it into TRON's owner-on-the-web principal for
//! that one plan, and TRON limits that principal to the two actions.

use disc_sha256::Sha256;

/// How long a step-up challenge lives, and how old a [`StepUp`] may be when
/// it is used: five minutes, the passkey challenge lifetime the Portal
/// already uses (`flynnos_webauthn::challenge::DEFAULT_TTL_MS`).
pub const STEP_UP_TTL_MS: i64 = flynnos_webauthn::challenge::DEFAULT_TTL_MS;

/// The longest action digest accepted (a hex SHA-256 is 64).
pub const MAX_ACTION_LEN: usize = 128;

const TAG: &[u8] = b"flynnos/owner-step-up/1\0";

/// The challenge book binding for a step-up: the session and the action.
pub(super) fn binding(session_id: &str, action: &str) -> String {
    format!("step-up:{session_id}:{action}")
}

/// An action digest: 1 to [`MAX_ACTION_LEN`] lowercase hex characters.
pub(super) fn action_ok(action: &str) -> bool {
    !action.is_empty()
        && action.len() <= MAX_ACTION_LEN
        && action
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The 48 bytes the challenge book is issued from: 16 random for the id,
/// then 32 that commit to the action (`SHA-256(tag || random || action)`).
pub(super) fn issue_bytes(random: &[u8; 48], action: &str) -> [u8; 48] {
    let mut h = Sha256::new();
    h.update(TAG);
    h.update(&random[16..]);
    h.update(action.as_bytes());
    let mut out = [0u8; 48];
    out[..16].copy_from_slice(&random[..16]);
    out[16..].copy_from_slice(&h.finalize());
    out
}

/// A verified step-up: this session's own passkey, with user verification,
/// approved this action at `at_ms`. Not `Clone`; only
/// [`super::Portal::finish_step_up`] makes one.
#[derive(Debug, PartialEq, Eq)]
pub struct StepUp {
    session_id: String,
    credential_id: String,
    passkey_id: String,
    action: String,
    at_ms: i64,
}

impl StepUp {
    pub(super) fn new(
        session_id: &str,
        credential_id: String,
        passkey_id: String,
        action: &str,
        at_ms: i64,
    ) -> Self {
        StepUp {
            session_id: session_id.to_string(),
            credential_id,
            passkey_id,
            action: action.to_string(),
            at_ms,
        }
    }

    /// The Portal session it was made on.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// The passkey's credential id, base64url.
    pub fn credential_id(&self) -> &str {
        &self.credential_id
    }

    /// The passkey's short id (`Passkey.id`): what the journal records, so
    /// the authenticator's own credential id is never written to history.
    pub fn passkey_id(&self) -> &str {
        &self.passkey_id
    }

    /// The action digest it approves.
    pub fn action(&self) -> &str {
        &self.action
    }

    /// When the assertion verified.
    pub fn at_ms(&self) -> i64 {
        self.at_ms
    }

    /// Whether it is still fresh at `now` (under [`STEP_UP_TTL_MS`]).
    pub fn fresh(&self, now: i64) -> bool {
        (0..=STEP_UP_TTL_MS).contains(&(now - self.at_ms))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_commits_to_the_action() {
        let r = [7u8; 48];
        let a = issue_bytes(&r, "aa");
        let b = issue_bytes(&r, "ab");
        assert_eq!(a[..16], r[..16], "the id part is the random part");
        assert_ne!(a[16..], b[16..], "another action, another challenge");
        assert_ne!(a[16..], r[16..], "never the raw random bytes");
    }

    #[test]
    fn action_digests_are_plain_hex() {
        assert!(action_ok(&"0f".repeat(32)));
        for bad in ["", "AB", "a:b", "g0", &"a".repeat(MAX_ACTION_LEN + 1)] {
            assert!(!action_ok(bad), "{bad}");
        }
    }

    #[test]
    fn a_step_up_ages_out() {
        let s = StepUp::new("s", "c".into(), "k".into(), "aa", 1000);
        assert!(s.fresh(1000));
        assert!(s.fresh(1000 + STEP_UP_TTL_MS));
        assert!(!s.fresh(1001 + STEP_UP_TTL_MS));
        assert!(!s.fresh(999), "from the future is not fresh");
    }
}
