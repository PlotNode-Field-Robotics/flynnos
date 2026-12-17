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
use ring::hmac;

/// Where a verifier gets its challenge from. Two phases: `open` finds the
/// challenge for an answer; `finish` runs once the answer has fully verified.
/// A [`ChallengeBook`] burns the challenge in `open` (every try uses it up);
/// [`StatelessChallenges`] records it as used only in `finish` (a bad answer
/// cannot burn someone else's challenge).
pub trait ChallengeSource {
    fn open(
        &mut self,
        id: &str,
        purpose: Purpose,
        binding: &str,
        now_ms: i64,
    ) -> Result<[u8; 32], Error>;

    fn finish(&mut self, id: &str, now_ms: i64) -> Result<(), Error>;
}

impl ChallengeSource for ChallengeBook {
    fn open(
        &mut self,
        id: &str,
        purpose: Purpose,
        binding: &str,
        now_ms: i64,
    ) -> Result<[u8; 32], Error> {
        self.take(id, purpose, binding, now_ms)
    }

    fn finish(&mut self, _id: &str, _now_ms: i64) -> Result<(), Error> {
        Ok(())
    }
}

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
    /// A fresh check that approves one named action as the owner (FT-466):
    /// its binding names the session and the action's digest.
    StepUp,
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

/// Challenges that need no stored entry, for the one place strangers can
/// reach: starting a sign-in. Nothing a stranger does adds to memory, so a
/// flood of begins cannot push anyone's pending challenge out.
///
/// The id handed to the browser is `nonce(16) || expiry_ms(8) || mac(32)`,
/// base64url, where `mac` is HMAC-SHA256 under a key held only in memory
/// (made at start; a restart voids pending sign-ins) over a tag, the nonce,
/// the expiry, the purpose and the binding. The challenge itself is a second,
/// differently tagged HMAC of the same fields, so it is unpredictable
/// without the key and the server need not store it.
///
/// Single use: an id is recorded as used only in [`ChallengeSource::finish`],
/// i.e. after a fully valid answer, so only a passkey holder can add to the
/// used set. It is pruned by expiry and bounded; if it were ever full the
/// next sign-in is refused (fail closed) rather than allowing a replay.
///
/// Time only moves forward here (FT-454): the set remembers the highest
/// `now_ms` it has been given and both the expiry check and the pruning use
/// that, never the caller's clock alone. If the wall clock steps back, an
/// answer that was already used stays used (its entry is not pruned early)
/// and an expired challenge does not come back to life.
pub struct StatelessChallenges {
    key: hmac::Key,
    ttl_ms: i64,
    used: Vec<([u8; 16], i64)>,
    /// The highest time seen by `open` or `finish`.
    high_ms: i64,
}

/// Valid sign-ins inside one expiry window, at most.
pub const MAX_USED: usize = 4096;
const ID_LEN: usize = 16 + 8 + 32;

fn fields(tag: &[u8], nonce: &[u8; 16], expiry: i64, purpose: Purpose, binding: &str) -> Vec<u8> {
    let mut m = Vec::with_capacity(tag.len() + 40 + binding.len());
    m.extend_from_slice(tag);
    m.extend_from_slice(nonce);
    m.extend_from_slice(&expiry.to_be_bytes());
    m.push(match purpose {
        Purpose::Register => 1,
        Purpose::SignIn => 2,
        Purpose::Reauth => 3,
        Purpose::StepUp => 4,
    });
    m.extend_from_slice(binding.as_bytes());
    m
}

impl StatelessChallenges {
    pub fn new(key: &[u8; 32], ttl_ms: i64) -> StatelessChallenges {
        StatelessChallenges {
            key: hmac::Key::new(hmac::HMAC_SHA256, key),
            ttl_ms,
            used: Vec::new(),
            high_ms: i64::MIN,
        }
    }

    /// The caller's time, or the highest time seen so far if that is later.
    fn clock(&mut self, now_ms: i64) -> i64 {
        self.high_ms = self.high_ms.max(now_ms);
        self.high_ms
    }

    pub fn issue(&self, nonce: &[u8; 16], purpose: Purpose, binding: &str, now_ms: i64) -> Issued {
        let expiry = now_ms.saturating_add(self.ttl_ms);
        let mac = hmac::sign(&self.key, &fields(b"id", nonce, expiry, purpose, binding));
        let chal = hmac::sign(&self.key, &fields(b"chal", nonce, expiry, purpose, binding));
        let mut id = Vec::with_capacity(ID_LEN);
        id.extend_from_slice(nonce);
        id.extend_from_slice(&expiry.to_be_bytes());
        id.extend_from_slice(mac.as_ref());
        Issued {
            id: b64::encode(&id),
            challenge_b64: b64::encode(&chal.as_ref()[..32]),
        }
    }

    pub fn used_len(&self) -> usize {
        self.used.len()
    }

    /// Split a checked id into its nonce and expiry (the mac is verified).
    fn parse(&self, id: &str, purpose: Purpose, binding: &str) -> Result<([u8; 16], i64), Error> {
        let raw = b64::decode(id).ok_or(Error::ChallengeUnknown)?;
        if raw.len() != ID_LEN {
            return Err(Error::ChallengeUnknown);
        }
        let nonce: [u8; 16] = raw[..16].try_into().unwrap();
        let expiry = i64::from_be_bytes(raw[16..24].try_into().unwrap());
        hmac::verify(
            &self.key,
            &fields(b"id", &nonce, expiry, purpose, binding),
            &raw[24..],
        )
        .map_err(|_| Error::ChallengeUnknown)?;
        Ok((nonce, expiry))
    }
}

impl ChallengeSource for StatelessChallenges {
    fn open(
        &mut self,
        id: &str,
        purpose: Purpose,
        binding: &str,
        now_ms: i64,
    ) -> Result<[u8; 32], Error> {
        let (nonce, expiry) = self.parse(id, purpose, binding)?;
        let now_ms = self.clock(now_ms);
        if now_ms > expiry {
            return Err(Error::ChallengeExpired);
        }
        if self.used.iter().any(|(n, _)| *n == nonce) {
            return Err(Error::ChallengeUnknown);
        }
        let chal = hmac::sign(
            &self.key,
            &fields(b"chal", &nonce, expiry, purpose, binding),
        );
        Ok(chal.as_ref()[..32].try_into().unwrap())
    }

    fn finish(&mut self, id: &str, now_ms: i64) -> Result<(), Error> {
        // the id was checked by `open`; re-read its nonce and expiry
        let raw = b64::decode(id).ok_or(Error::ChallengeUnknown)?;
        if raw.len() != ID_LEN {
            return Err(Error::ChallengeUnknown);
        }
        let nonce: [u8; 16] = raw[..16].try_into().unwrap();
        let expiry = i64::from_be_bytes(raw[16..24].try_into().unwrap());
        let now_ms = self.clock(now_ms);
        self.used.retain(|(_, e)| *e >= now_ms);
        if self.used.iter().any(|(n, _)| *n == nonce) || self.used.len() >= MAX_USED {
            return Err(Error::ChallengeUnknown);
        }
        self.used.push((nonce, expiry));
        Ok(())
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

    #[test]
    fn stateless_open_finish_and_replay() {
        let mut c = StatelessChallenges::new(&[7; 32], 1000);
        let i = c.issue(&[1; 16], Purpose::SignIn, "", 0);
        let want = b64::decode(&i.challenge_b64).unwrap();
        assert_eq!(
            c.open(&i.id, Purpose::SignIn, "", 10).unwrap().as_slice(),
            want.as_slice()
        );
        // opening again is fine until a valid answer finishes it
        assert!(c.open(&i.id, Purpose::SignIn, "", 11).is_ok());
        c.finish(&i.id, 12).unwrap();
        assert_eq!(
            c.open(&i.id, Purpose::SignIn, "", 13),
            Err(Error::ChallengeUnknown)
        );
        assert_eq!(c.finish(&i.id, 13), Err(Error::ChallengeUnknown));
    }

    #[test]
    fn stateless_refusals() {
        let mut c = StatelessChallenges::new(&[7; 32], 1000);
        let i = c.issue(&[1; 16], Purpose::SignIn, "", 0);
        assert_eq!(
            c.open(&i.id, Purpose::SignIn, "", 1001),
            Err(Error::ChallengeExpired)
        );
        assert_eq!(
            c.open(&i.id, Purpose::Reauth, "", 1),
            Err(Error::ChallengeUnknown),
            "another purpose"
        );
        assert_eq!(
            c.open(&i.id, Purpose::SignIn, "x", 1),
            Err(Error::ChallengeUnknown),
            "another binding"
        );
        // another key, a flipped bit, junk
        let mut other = StatelessChallenges::new(&[8; 32], 1000);
        assert_eq!(
            other.open(&i.id, Purpose::SignIn, "", 1),
            Err(Error::ChallengeUnknown)
        );
        let mut raw = b64::decode(&i.id).unwrap();
        raw[3] ^= 1;
        assert_eq!(
            c.open(&b64::encode(&raw), Purpose::SignIn, "", 1),
            Err(Error::ChallengeUnknown)
        );
        for junk in ["", "AAAA", "not base64!"] {
            assert_eq!(
                c.open(junk, Purpose::SignIn, "", 1),
                Err(Error::ChallengeUnknown)
            );
        }
    }

    #[test]
    fn stateless_time_never_goes_back() {
        let mut c = StatelessChallenges::new(&[7; 32], 1000);
        let a = c.issue(&[1; 16], Purpose::SignIn, "", 0);
        c.finish(&a.id, 500).unwrap();
        // a later sign-in moves the high-water mark past a's expiry (1000)...
        let b = c.issue(&[2; 16], Purpose::SignIn, "", 5000);
        c.finish(&b.id, 5001).unwrap();
        assert_eq!(c.used_len(), 1, "a was pruned against the high mark");
        // ...then the wall clock steps back: a stays expired, so it cannot
        // be replayed even though its entry is gone
        assert_eq!(
            c.open(&a.id, Purpose::SignIn, "", 10),
            Err(Error::ChallengeExpired)
        );
        // an entry that is still live is not pruned early by a backward step
        let d = c.issue(&[3; 16], Purpose::SignIn, "", 5002);
        c.finish(&d.id, 5003).unwrap();
        assert_eq!(c.finish(&d.id, 1), Err(Error::ChallengeUnknown));
        assert_eq!(
            c.open(&d.id, Purpose::SignIn, "", 1),
            Err(Error::ChallengeUnknown)
        );
        assert_eq!(c.used_len(), 2, "a backward clock pruned nothing");
    }

    #[test]
    fn stateless_issue_stores_nothing_and_used_set_is_pruned_and_bounded() {
        let mut c = StatelessChallenges::new(&[7; 32], 1000);
        for n in 0..=255u8 {
            c.issue(&[n; 16], Purpose::SignIn, "", 0);
        }
        assert_eq!(c.used_len(), 0, "begins add nothing");
        let a = c.issue(&[1; 16], Purpose::SignIn, "", 0);
        c.finish(&a.id, 5).unwrap();
        assert_eq!(c.used_len(), 1);
        let b = c.issue(&[2; 16], Purpose::SignIn, "", 5000);
        c.finish(&b.id, 5001).unwrap();
        assert_eq!(c.used_len(), 1, "the expired entry was pruned");
        // fill to the bound: further sign-ins fail closed
        let mut c = StatelessChallenges::new(&[7; 32], 1_000_000);
        for n in 0..MAX_USED {
            let mut nonce = [0u8; 16];
            nonce[..8].copy_from_slice(&(n as u64).to_be_bytes());
            let i = c.issue(&nonce, Purpose::SignIn, "", 0);
            c.finish(&i.id, 1).unwrap();
        }
        let extra = c.issue(&[0xff; 16], Purpose::SignIn, "", 0);
        assert_eq!(c.finish(&extra.id, 2), Err(Error::ChallengeUnknown));
    }
}
