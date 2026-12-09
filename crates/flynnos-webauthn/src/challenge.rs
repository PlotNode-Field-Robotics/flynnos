//! Server-held, single-use challenges.
//!
//! The server makes a challenge, remembers it here under an opaque id, and
//! hands both to the browser. At verification the id is looked up and the
//! entry is REMOVED in the same step, whether or not the rest of the check
//! passes: a challenge can be tried once. It must also be unexpired, issued
//! for the same [`Purpose`], and bound to the same `binding` string the
//! caller passes (an enrol-link id, a session id, or "" for sign-in).
//!
//! Randomness is the caller's: [`ChallengeBook::issue`] takes 48 random bytes
//! (16 for the id, 32 for the challenge). Time is the caller's too (`now_ms`).
//! The book is bounded: at `max` entries the oldest go first, so a flood of
//! begin requests cannot grow memory (rate limits are the caller's).

use crate::b64;
use crate::error::Error;

/// What a challenge is for. A challenge for one purpose never verifies another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    /// Adding a passkey.
    Register,
    /// Signing in.
    SignIn,
    /// A fresh check from an existing passkey before a sensitive step
    /// (adding another passkey).
    Reauth,
}

#[derive(Debug)]
struct Pending {
    id: [u8; 16],
    challenge: [u8; 32],
    purpose: Purpose,
    binding: String,
    expires_ms: i64,
}

/// What `issue` gives back: both go to the browser.
#[derive(Debug, Clone)]
pub struct Issued {
    /// Opaque id the browser returns with its answer (hex).
    pub id: String,
    /// The bytes the browser must sign over, as base64url (WebAuthn `challenge`).
    pub challenge_b64: String,
}

#[derive(Debug)]
pub struct ChallengeBook {
    ttl_ms: i64,
    max: usize,
    pending: Vec<Pending>,
}

/// Five minutes: a person may take a moment over Face ID.
pub const DEFAULT_TTL_MS: i64 = 5 * 60 * 1000;
pub const DEFAULT_MAX: usize = 256;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<[u8; 16]> {
    if s.len() != 32 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

impl Default for ChallengeBook {
    fn default() -> Self {
        ChallengeBook::new(DEFAULT_TTL_MS, DEFAULT_MAX)
    }
}

impl ChallengeBook {
    pub fn new(ttl_ms: i64, max: usize) -> ChallengeBook {
        ChallengeBook {
            ttl_ms,
            max: max.max(1),
            pending: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn issue(
        &mut self,
        random: &[u8; 48],
        purpose: Purpose,
        binding: &str,
        now_ms: i64,
    ) -> Issued {
        self.pending.retain(|p| p.expires_ms >= now_ms);
        while self.pending.len() >= self.max {
            self.pending.remove(0);
        }
        let id: [u8; 16] = random[..16].try_into().unwrap();
        let challenge: [u8; 32] = random[16..].try_into().unwrap();
        self.pending.push(Pending {
            id,
            challenge,
            purpose,
            binding: binding.to_string(),
            expires_ms: now_ms.saturating_add(self.ttl_ms),
        });
        Issued {
            id: hex(&id),
            challenge_b64: b64::encode(&challenge),
        }
    }

    /// Look up and remove. The entry is gone after this call even when it
    /// returns an error other than `ChallengeUnknown`.
    pub fn take(
        &mut self,
        id: &str,
        purpose: Purpose,
        binding: &str,
        now_ms: i64,
    ) -> Result<[u8; 32], Error> {
        let id = unhex(id).ok_or(Error::ChallengeUnknown)?;
        let at = self
            .pending
            .iter()
            .position(|p| p.id == id)
            .ok_or(Error::ChallengeUnknown)?;
        let p = self.pending.remove(at);
        if now_ms > p.expires_ms {
            return Err(Error::ChallengeExpired);
        }
        if p.purpose != purpose {
            return Err(Error::ChallengeWrongPurpose);
        }
        if p.binding != binding {
            return Err(Error::ChallengeWrongBinding);
        }
        Ok(p.challenge)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rnd(n: u8) -> [u8; 48] {
        [n; 48]
    }

    #[test]
    fn single_use() {
        let mut b = ChallengeBook::default();
        let i = b.issue(&rnd(1), Purpose::SignIn, "", 0);
        assert!(b.take(&i.id, Purpose::SignIn, "", 10).is_ok());
        assert_eq!(
            b.take(&i.id, Purpose::SignIn, "", 10),
            Err(Error::ChallengeUnknown)
        );
    }

    #[test]
    fn a_wrong_try_burns_it() {
        let mut b = ChallengeBook::default();
        let i = b.issue(&rnd(1), Purpose::SignIn, "s1", 0);
        assert_eq!(
            b.take(&i.id, Purpose::Register, "s1", 1),
            Err(Error::ChallengeWrongPurpose)
        );
        assert_eq!(
            b.take(&i.id, Purpose::SignIn, "s1", 1),
            Err(Error::ChallengeUnknown)
        );
        let i = b.issue(&rnd(2), Purpose::SignIn, "s1", 0);
        assert_eq!(
            b.take(&i.id, Purpose::SignIn, "s2", 1),
            Err(Error::ChallengeWrongBinding)
        );
        assert!(b.is_empty());
    }

    #[test]
    fn expiry_and_bounds() {
        let mut b = ChallengeBook::new(1000, 3);
        let i = b.issue(&rnd(1), Purpose::SignIn, "", 0);
        assert_eq!(
            b.take(&i.id, Purpose::SignIn, "", 1001),
            Err(Error::ChallengeExpired)
        );
        let first = b.issue(&rnd(1), Purpose::SignIn, "", 0);
        for n in 2..=4 {
            b.issue(&rnd(n), Purpose::SignIn, "", 0);
        }
        assert_eq!(b.len(), 3);
        assert_eq!(
            b.take(&first.id, Purpose::SignIn, "", 0),
            Err(Error::ChallengeUnknown),
            "oldest dropped"
        );
        assert_eq!(
            b.take("nothex", Purpose::SignIn, "", 0),
            Err(Error::ChallengeUnknown)
        );
    }
}
