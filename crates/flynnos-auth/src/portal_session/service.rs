//! The Portal sign-in flows over a [`PortalState`] the caller loads and saves
//! (under the store lock, read-modify-write: see [`super::PortalStore`]).
//!
//! Every `finish_*` may change the state even when it returns an error (a
//! burned try on an enrol link); always save what the closure left.

use super::model::{EnrolLink, LinkKind, Passkey, PortalState, Session};
use super::principal::{PortalPrincipal, RequestCreds, RouteRefusal, portal_cookie};
use super::step_up::{self, StepUp};
use super::{
    DAY_MS, DEFAULT_IDLE_DAYS, ENROL_LINK, ENROL_LINK_TTL_MS, MAX_LINK_TRIES, MAX_LINKS,
    MAX_PASSKEYS, MAX_SESSIONS, PORTAL_SESSION, REAUTH_FRESH_MS, TOUCH_EVERY_MS,
};
use crate::Rng;
use crate::limit::Limiter;
use crate::secret::{self, ct_eq};
use flynnos_webauthn::{
    AssertionInput, ChallengeBook, Issued, Purpose, RegistrationInput, RelyingParty,
    StatelessChallenges, StoredCredential, VerifiedAssertion, b64, verify_assertion,
    verify_registration,
};
use std::net::IpAddr;
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalError {
    /// Too many sign-in attempts; try again in this many seconds.
    RateLimited(u64),
    /// The passkey check refused it (the code says why; log it, show a
    /// plain "that did not work").
    Webauthn(flynnos_webauthn::Error),
    /// The enrol link is unknown, used up, expired or malformed.
    BadLink,
    /// A first-passkey link while a passkey already exists, or a mint of one.
    AlreadyEnrolled,
    TooManyPasskeys,
    /// That credential is already enrolled.
    DuplicateCredential,
    /// The assertion names a credential we do not have.
    UnknownCredential,
    /// Adding a passkey needs a fresh check from an existing one.
    NeedsExistingPasskey,
    /// Refused: it would remove the only passkey.
    LastPasskey,
    NotFound,
    BadLabel,
}

impl PortalError {
    pub fn code(self) -> &'static str {
        match self {
            PortalError::RateLimited(_) => "rate_limited",
            PortalError::Webauthn(e) => e.code(),
            PortalError::BadLink => "bad_link",
            PortalError::AlreadyEnrolled => "already_enrolled",
            PortalError::TooManyPasskeys => "too_many_passkeys",
            PortalError::DuplicateCredential => "duplicate_credential",
            PortalError::UnknownCredential => "unknown_credential",
            PortalError::NeedsExistingPasskey => "needs_existing_passkey",
            PortalError::LastPasskey => "last_passkey",
            PortalError::NotFound => "not_found",
            PortalError::BadLabel => "bad_label",
        }
    }
}

impl std::fmt::Display for PortalError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for PortalError {}

impl From<flynnos_webauthn::Error> for PortalError {
    fn from(e: flynnos_webauthn::Error) -> Self {
        PortalError::Webauthn(e)
    }
}

/// Marker: "this call is made by the owner path on ARCADE" (`sudo flynnosd
/// owner ...`). Minting an enrol link needs one, so a reviewer can grep for
/// every place that claims to be the owner path. No HTTP handler may make one.
pub struct OwnerPath(());

impl OwnerPath {
    /// Call only from the local, root-run owner CLI.
    pub fn from_local_owner_cli() -> OwnerPath {
        OwnerPath(())
    }
}

#[derive(Clone, Debug)]
pub struct PortalConfig {
    pub rp: RelyingParty,
    /// A session unused this long ends.
    pub idle_ms: i64,
    /// Optional hard cap on a session's age since sign-in, however busy.
    /// `None` (the default) means only the idle limit applies.
    pub absolute_ms: Option<i64>,
    pub enrol_link_ttl_ms: i64,
    /// Per client address, spent by every begin and finish call. The key must
    /// be the real client address (see [`client_key`]), never the proxy's.
    pub per_addr_per_min: u32,
    pub per_addr_burst: u32,
    /// Spent only by FAILED finish calls, from any address. It never blocks a
    /// successful sign-in (the answer is checked first), so strangers cannot
    /// lock Flynn out by making noise; it only turns a flood of failures into
    /// plain `RateLimited` answers.
    pub overall_per_min: u32,
    pub overall_burst: u32,
}

impl PortalConfig {
    pub fn new(rp: RelyingParty) -> PortalConfig {
        PortalConfig {
            rp,
            idle_ms: i64::from(DEFAULT_IDLE_DAYS) * DAY_MS,
            absolute_ms: None,
            enrol_link_ttl_ms: ENROL_LINK_TTL_MS,
            per_addr_per_min: 6,
            per_addr_burst: 10,
            overall_per_min: 30,
            overall_burst: 60,
        }
    }
}

/// What the browser sends back for a registration.
pub struct RegistrationAnswer<'a> {
    pub challenge_id: &'a str,
    pub client_data_json: &'a [u8],
    pub attestation_object: &'a [u8],
}

/// What the browser sends back for an assertion.
pub struct AssertionAnswer<'a> {
    pub challenge_id: &'a str,
    pub credential_id: &'a [u8],
    pub authenticator_data: &'a [u8],
    pub client_data_json: &'a [u8],
    pub signature: &'a [u8],
}

/// A new session. Holds the secret cookie value: it goes to the browser once
/// and nowhere else (Debug hides it).
pub struct SignedIn {
    pub session_id: String,
    pub passkey_id: String,
    pub(super) secret: String,
    max_age_s: i64,
}

impl SignedIn {
    /// The `Set-Cookie` header value.
    pub fn set_cookie(&self) -> String {
        super::set_cookie(&self.secret, self.max_age_s)
    }
}

impl std::fmt::Debug for SignedIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignedIn")
            .field("session_id", &self.session_id)
            .field("passkey_id", &self.passkey_id)
            .field("secret", &"<hidden>")
            .finish()
    }
}

/// A checked session on a Portal route.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Authenticated {
    pub principal: PortalPrincipal,
    /// `last_seen` is old: call [`Portal::touch`] and re-send the cookie.
    pub touch: bool,
}

/// A token-shaped label is refused: the security page would have to hide it
/// ([`crate::leak_scan`]), and its passkey could not be told from another.
fn clean_label(label: &str, n: usize) -> Result<String, PortalError> {
    let t = label.trim();
    if t.is_empty() {
        return Ok(format!("passkey {n}"));
    }
    if t.chars().count() > 40
        || t.chars().any(char::is_control)
        || crate::leak_scan::token_shaped(t)
    {
        return Err(PortalError::BadLabel);
    }
    Ok(t.to_string())
}

fn random48(rng: &dyn Rng) -> [u8; 48] {
    let mut r = [0u8; 48];
    rng.fill(&mut r);
    r
}

pub struct Portal {
    cfg: PortalConfig,
    /// Challenges bound to an enrol link or to a signed-in session
    /// (registration, re-check). Reachable only with a valid 256-bit link or
    /// a live session, so a stranger cannot fill it and push Flynn's out.
    book: ChallengeBook,
    /// Sign-in challenges: stateless (an HMAC under a key held in memory), so
    /// nothing a stranger does adds an entry anywhere.
    signin: StatelessChallenges,
    per_addr: Limiter,
    overall: Limiter,
    /// The limiter clock is monotonic (`Instant`), never the wall clock.
    start: Instant,
    skew_ms: u64,
}

/// The rate-limit key for a request: the real client address.
///
/// `peer` is the typed TCP peer address (what the socket reports, never a
/// string built from a header or an `ip:port` text). Behind Caddy the peer is
/// always loopback, so keying on it would put every client in one bucket.
/// `x_forwarded_for` is therefore trusted ONLY when `peer` is a loopback
/// address (the proxy on this machine; anything else could have written the
/// header itself). The HTTP layer passes Caddy's whole `X-Forwarded-For`
/// value (several header lines joined with commas), comma list and all; the
/// LAST entry is used,
/// because Caddy appends the address it saw and earlier entries are whatever
/// the client claimed. A missing or unparsable value falls back to the peer.
/// IPv4-mapped IPv6 addresses are turned into plain IPv4 first, and IPv6
/// clients are keyed by their /64, so one household cannot mint endless keys.
pub fn client_key(peer: IpAddr, x_forwarded_for: Option<&str>) -> String {
    let peer_ip = peer.to_canonical();
    let ip = if peer_ip.is_loopback() {
        x_forwarded_for
            .and_then(|h| h.rsplit(',').next())
            .and_then(|last| last.trim().parse::<IpAddr>().ok())
            .map_or(peer_ip, |ip| ip.to_canonical())
    } else {
        peer_ip
    };
    match ip {
        IpAddr::V6(v6) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
        v4 => v4.to_string(),
    }
}

impl Portal {
    /// `rng` makes the in-memory key for sign-in challenges (a restart voids
    /// sign-ins in flight).
    pub fn new(cfg: PortalConfig, rng: &dyn Rng) -> Portal {
        let mut key = [0u8; 32];
        rng.fill(&mut key);
        let per_addr = Limiter::new(cfg.per_addr_per_min, cfg.per_addr_burst, 1024);
        let overall = Limiter::new(cfg.overall_per_min, cfg.overall_burst, 1);
        Portal {
            cfg,
            book: ChallengeBook::default(),
            signin: StatelessChallenges::new(&key, flynnos_webauthn::challenge::DEFAULT_TTL_MS),
            per_addr,
            overall,
            start: Instant::now(),
            skew_ms: 0,
        }
    }

    pub fn config(&self) -> &PortalConfig {
        &self.cfg
    }

    fn mono(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX) + self.skew_ms
    }

    /// Test hook: move the limiter clock forward.
    #[cfg(test)]
    pub(super) fn advance_mono(&mut self, ms: u64) {
        self.skew_ms += ms;
    }

    /// One token from this client address's bucket.
    fn spend_addr(&mut self, addr: &str) -> Result<(), PortalError> {
        let t = self.mono();
        self.per_addr
            .take(addr, t)
            .map_err(PortalError::RateLimited)
    }

    /// Called on every failed finish: one token from the overall bucket; when
    /// it is empty the failure is reported as `RateLimited` (no detail).
    fn note_failure(&mut self, e: PortalError) -> PortalError {
        if matches!(e, PortalError::RateLimited(_)) {
            return e;
        }
        let t = self.mono();
        match self.overall.take("*", t) {
            Ok(()) => e,
            Err(wait) => PortalError::RateLimited(wait),
        }
    }

    // ---------------------------------------------------------------- links

    /// Mint a one-time enrol link secret (shown once, by the owner CLI).
    ///
    /// `revoke_other_passkeys` (recovery links only; the owner path's default
    /// is TRUE): when the link is used, every passkey that existed before it
    /// is removed, so a lost or stolen device's passkey stops working. Pass
    /// false to add a device while keeping the others. Either way every other
    /// session is signed out.
    pub fn mint_enrol_link(
        &self,
        _owner: &OwnerPath,
        st: &mut PortalState,
        rng: &dyn Rng,
        kind: LinkKind,
        revoke_other_passkeys: bool,
        now: i64,
    ) -> Result<String, PortalError> {
        if kind == LinkKind::First && !st.passkeys.is_empty() {
            return Err(PortalError::AlreadyEnrolled);
        }
        st.enrol_links.retain(|l| l.expires >= now);
        while st.enrol_links.len() >= MAX_LINKS {
            st.enrol_links.remove(0);
        }
        let link = secret::new_secret(rng, ENROL_LINK);
        st.enrol_links.push(EnrolLink {
            hash: secret::hash(&link),
            kind,
            created: now,
            expires: now.saturating_add(self.cfg.enrol_link_ttl_ms),
            tries: 0,
            revoke_other_passkeys: kind == LinkKind::Recovery && revoke_other_passkeys,
        });
        Ok(link)
    }

    fn find_link(st: &PortalState, link: &str, now: i64) -> Result<usize, PortalError> {
        if !secret::shaped(link, ENROL_LINK) {
            return Err(PortalError::BadLink);
        }
        let h = secret::hash(link);
        let i = st
            .enrol_links
            .iter()
            .position(|l| ct_eq(l.hash.as_bytes(), h.as_bytes()))
            .ok_or(PortalError::BadLink)?;
        let l = &st.enrol_links[i];
        if now > l.expires || l.tries >= MAX_LINK_TRIES {
            return Err(PortalError::BadLink);
        }
        Ok(i)
    }

    fn link_usable(st: &PortalState, i: usize) -> Result<(), PortalError> {
        if st.enrol_links[i].kind == LinkKind::First && !st.passkeys.is_empty() {
            return Err(PortalError::AlreadyEnrolled);
        }
        Ok(())
    }

    // --------------------------------------------------------------- enrol

    /// Start enrolling with a link: a registration challenge bound to it.
    pub fn begin_enrol(
        &mut self,
        st: &PortalState,
        link: &str,
        rng: &dyn Rng,
        now: i64,
        addr: &str,
    ) -> Result<Issued, PortalError> {
        // the 256-bit link is checked before anything is spent: a wrong guess
        // costs nobody a token (and cannot be brute-forced)
        let i = Self::find_link(st, link, now)?;
        Self::link_usable(st, i)?;
        self.spend_addr(addr)?;
        Ok(self.book.issue(
            &random48(rng),
            Purpose::Register,
            &st.enrol_links[i].hash,
            now,
        ))
    }

    /// Finish enrolling: verify the registration, store the passkey, use up
    /// the link, start a session. A `Recovery` link signs every other
    /// session out. A failed attempt burns a try on the link.
    #[allow(clippy::too_many_arguments)] // one flat call per request field
    pub fn finish_enrol(
        &mut self,
        st: &mut PortalState,
        link: &str,
        answer: &RegistrationAnswer<'_>,
        label: &str,
        rng: &dyn Rng,
        now: i64,
        addr: &str,
    ) -> Result<SignedIn, PortalError> {
        let i = Self::find_link(st, link, now)?;
        Self::link_usable(st, i)?;
        self.spend_addr(addr)?;
        let kind = st.enrol_links[i].kind;
        let revoke_others = st.enrol_links[i].revoke_other_passkeys;
        let binding = st.enrol_links[i].hash.clone();
        let replaces_all = kind == LinkKind::Recovery && revoke_others;
        let result = self.register(st, answer, &binding, label, replaces_all, rng, now);
        match result {
            Ok(passkey_id) => {
                st.enrol_links.remove(i);
                // a first passkey exists now: no other first-passkey link may live
                st.enrol_links.retain(|l| l.kind != LinkKind::First);
                if kind == LinkKind::Recovery {
                    st.sessions.clear();
                    if revoke_others {
                        st.passkeys.retain(|p| p.id == passkey_id);
                    }
                }
                Ok(self.new_session(st, &passkey_id, addr, rng, now))
            }
            Err(e) => {
                st.enrol_links[i].tries += 1;
                if st.enrol_links[i].tries >= MAX_LINK_TRIES {
                    st.enrol_links.remove(i);
                }
                Err(self.note_failure(e))
            }
        }
    }

    /// Verify a registration and add the passkey; returns its id.
    #[allow(clippy::too_many_arguments)] // one flat call per request field
    fn register(
        &mut self,
        st: &mut PortalState,
        answer: &RegistrationAnswer<'_>,
        binding: &str,
        label: &str,
        replaces_all: bool,
        rng: &dyn Rng,
        now: i64,
    ) -> Result<String, PortalError> {
        let reg = verify_registration(
            &self.cfg.rp,
            &mut self.book,
            now,
            &RegistrationInput {
                challenge_id: answer.challenge_id,
                binding,
                client_data_json: answer.client_data_json,
                attestation_object: answer.attestation_object,
            },
        )?;
        let cid = b64::encode(&reg.credential_id);
        if st.passkeys.iter().any(|p| p.credential_id == cid) {
            return Err(PortalError::DuplicateCredential);
        }
        // a revoking recovery removes every old passkey right after this, so
        // the cap must not stop it
        if !replaces_all && st.passkeys.len() >= MAX_PASSKEYS {
            return Err(PortalError::TooManyPasskeys);
        }
        let label = clean_label(label, st.passkeys.len() + 1)?;
        let id = secret::new_id(rng, 6);
        st.passkeys.push(Passkey {
            id: id.clone(),
            credential_id: cid,
            alg: reg.public_key.alg_name().to_string(),
            key: b64::encode(reg.public_key.key_bytes()),
            counter: reg.counter,
            created: now,
            last_used: None,
            label,
            backup_eligible: reg.backup_eligible,
        });
        Ok(id)
    }

    // ------------------------------------------------------------- sign in

    pub fn begin_signin(
        &mut self,
        rng: &dyn Rng,
        now: i64,
        addr: &str,
    ) -> Result<Issued, PortalError> {
        self.spend_addr(addr)?;
        let mut nonce = [0u8; 16];
        rng.fill(&mut nonce);
        Ok(self.signin.issue(&nonce, Purpose::SignIn, "", now))
    }

    /// The credential ids to offer the browser (`allowCredentials`).
    pub fn credential_ids(st: &PortalState) -> Vec<String> {
        st.passkeys
            .iter()
            .map(|p| p.credential_id.clone())
            .collect()
    }

    /// Check an assertion against the stored passkey. On success the
    /// counter and last use are saved in `st`. Unknown credentials still burn
    /// the challenge.
    fn assert_with(
        &mut self,
        st: &mut PortalState,
        a: &AssertionAnswer<'_>,
        purpose: Purpose,
        binding: &str,
        now: i64,
    ) -> Result<(usize, VerifiedAssertion), PortalError> {
        let cid = b64::encode(a.credential_id);
        let Some(i) = st
            .passkeys
            .iter()
            .position(|p| ct_eq(p.credential_id.as_bytes(), cid.as_bytes()))
        else {
            if purpose != Purpose::SignIn {
                let _ = self.book.take(a.challenge_id, purpose, binding, now);
            }
            return Err(PortalError::UnknownCredential);
        };
        let p = &st.passkeys[i];
        let key = b64::decode(&p.key)
            .ok_or(flynnos_webauthn::Error::BadKey)
            .and_then(|k| flynnos_webauthn::PublicKey::from_stored(&p.alg, &k))?;
        let input = AssertionInput {
            challenge_id: a.challenge_id,
            purpose,
            binding,
            credential_id: a.credential_id,
            authenticator_data: a.authenticator_data,
            client_data_json: a.client_data_json,
            signature: a.signature,
        };
        let stored = StoredCredential {
            credential_id: a.credential_id,
            public_key: &key,
            counter: p.counter,
        };
        // sign-in challenges are stateless; the others live in the book
        let v = if purpose == Purpose::SignIn {
            verify_assertion(&self.cfg.rp, &mut self.signin, now, &input, &stored)?
        } else {
            verify_assertion(&self.cfg.rp, &mut self.book, now, &input, &stored)?
        };
        let p = &mut st.passkeys[i];
        p.counter = v.new_counter();
        p.last_used = Some(now);
        Ok((i, v))
    }

    /// Verify a sign-in and start a new session. A fresh session secret is
    /// made every time; if the browser still sent an old cookie, that
    /// session is dropped (rotation).
    #[allow(clippy::too_many_arguments)] // one flat call per request field
    pub fn finish_signin(
        &mut self,
        st: &mut PortalState,
        a: &AssertionAnswer<'_>,
        old_cookie: Option<&str>,
        rng: &dyn Rng,
        now: i64,
        addr: &str,
    ) -> Result<SignedIn, PortalError> {
        self.spend_addr(addr)?;
        let (i, _) = match self.assert_with(st, a, Purpose::SignIn, "", now) {
            Ok(x) => x,
            Err(e) => return Err(self.note_failure(e)),
        };
        if let Some(old) = old_cookie {
            let h = secret::hash(old);
            st.sessions
                .retain(|s| !ct_eq(s.hash.as_bytes(), h.as_bytes()));
        }
        let pid = st.passkeys[i].id.clone();
        Ok(self.new_session(st, &pid, addr, rng, now))
    }

    fn new_session(
        &self,
        st: &mut PortalState,
        passkey_id: &str,
        addr: &str,
        rng: &dyn Rng,
        now: i64,
    ) -> SignedIn {
        let idle = self.cfg.idle_ms;
        let absolute = self.cfg.absolute_ms;
        st.sessions
            .retain(|s| now - s.last_seen <= idle && absolute.is_none_or(|a| now - s.created <= a));
        while st.sessions.len() >= MAX_SESSIONS {
            if let Some(oldest) = st
                .sessions
                .iter()
                .enumerate()
                .min_by_key(|(_, s)| s.last_seen)
                .map(|(i, _)| i)
            {
                st.sessions.remove(oldest);
            }
        }
        let secret = secret::new_secret(rng, PORTAL_SESSION);
        let id = secret::new_id(rng, 6);
        st.sessions.push(Session {
            id: id.clone(),
            hash: secret::hash(&secret),
            passkey_id: passkey_id.to_string(),
            created: now,
            last_seen: now,
            source: addr.chars().take(64).collect(),
        });
        SignedIn {
            session_id: id,
            passkey_id: passkey_id.to_string(),
            secret,
            max_age_s: self.max_age_s(),
        }
    }

    // ------------------------------------------------------------ sessions

    /// Check the request's cookie on a Portal route.
    pub fn authenticate(
        &self,
        st: &PortalState,
        creds: &RequestCreds<'_>,
        now: i64,
    ) -> Result<Authenticated, RouteRefusal> {
        let value = portal_cookie(creds)?;
        let h = secret::hash(value);
        let s = st
            .sessions
            .iter()
            .find(|s| ct_eq(s.hash.as_bytes(), h.as_bytes()))
            .ok_or(RouteRefusal::BadCredential)?;
        if now - s.last_seen > self.cfg.idle_ms
            || self.cfg.absolute_ms.is_some_and(|a| now - s.created > a)
        {
            return Err(RouteRefusal::Expired);
        }
        if st.passkey(&s.passkey_id).is_none() {
            return Err(RouteRefusal::BadCredential);
        }
        Ok(Authenticated {
            principal: PortalPrincipal::new(s.id.clone(), s.passkey_id.clone()),
            touch: now - s.last_seen >= TOUCH_EVERY_MS,
        })
    }

    /// Record use (and let the caller re-send the cookie to slide its expiry).
    pub fn touch(&self, st: &mut PortalState, session_id: &str, now: i64) -> bool {
        match st.sessions.iter_mut().find(|s| s.id == session_id) {
            Some(s) => {
                s.last_seen = s.last_seen.max(now);
                true
            }
            None => false,
        }
    }

    /// The `Set-Cookie` value that renews a session's cookie lifetime. The
    /// caller has the secret from the request's cookie.
    pub fn renew_cookie(&self, cookie_secret: &str) -> String {
        super::set_cookie(cookie_secret, self.max_age_s())
    }

    /// Cookie `Max-Age`: the idle limit, or the absolute limit if shorter.
    /// (The server enforces both regardless of what the browser keeps.)
    fn max_age_s(&self) -> i64 {
        let ms = self
            .cfg
            .absolute_ms
            .map_or(self.cfg.idle_ms, |a| a.min(self.cfg.idle_ms));
        ms / 1000
    }

    // ---------------------------------------------------- add a passkey

    /// A fresh check from an existing passkey, the proof a new passkey needs.
    pub fn begin_reauth(
        &mut self,
        st: &PortalState,
        who: &PortalPrincipal,
        rng: &dyn Rng,
        now: i64,
        addr: &str,
    ) -> Result<Issued, PortalError> {
        self.spend_addr(addr)?;
        if !st.sessions.iter().any(|s| s.id == who.session_id()) {
            return Err(PortalError::NeedsExistingPasskey);
        }
        Ok(self
            .book
            .issue(&random48(rng), Purpose::Reauth, who.session_id(), now))
    }

    /// Verify the re-check. The result is the proof [`Portal::begin_add_passkey`]
    /// and [`Portal::finish_add_passkey`] need; it is not `Clone`, expires in
    /// [`REAUTH_FRESH_MS`], and `finish_add_passkey` consumes it.
    pub fn finish_reauth(
        &mut self,
        st: &mut PortalState,
        who: &PortalPrincipal,
        a: &AssertionAnswer<'_>,
        now: i64,
        addr: &str,
    ) -> Result<VerifiedAssertion, PortalError> {
        self.spend_addr(addr)?;
        match self.assert_with(st, a, Purpose::Reauth, who.session_id(), now) {
            Ok((_, v)) => Ok(v),
            Err(e) => Err(self.note_failure(e)),
        }
    }

    /// Is `proof` a fresh (under [`REAUTH_FRESH_MS`]) passkey check, from an
    /// enrolled passkey, bound to this very session? Used for adding a
    /// passkey and for revoking a passkey or an agent token.
    pub(super) fn check_proof(
        st: &PortalState,
        who: &PortalPrincipal,
        proof: &VerifiedAssertion,
        now: i64,
    ) -> Result<(), PortalError> {
        let cid = b64::encode(proof.credential_id());
        let fresh = (0..=REAUTH_FRESH_MS).contains(&(now - proof.at_ms()));
        if proof.purpose() != Purpose::Reauth
            || proof.binding() != who.session_id()
            || !fresh
            || !st.passkeys.iter().any(|p| p.credential_id == cid)
            || !st.sessions.iter().any(|s| s.id == who.session_id())
        {
            return Err(PortalError::NeedsExistingPasskey);
        }
        Ok(())
    }

    pub fn begin_add_passkey(
        &mut self,
        st: &PortalState,
        who: &PortalPrincipal,
        proof: &VerifiedAssertion,
        rng: &dyn Rng,
        now: i64,
        addr: &str,
    ) -> Result<Issued, PortalError> {
        self.spend_addr(addr)?;
        Self::check_proof(st, who, proof, now)?;
        Ok(self
            .book
            .issue(&random48(rng), Purpose::Register, who.session_id(), now))
    }

    /// Verify the new passkey's registration and store it. Consumes `proof`.
    #[allow(clippy::too_many_arguments)] // one flat call per request field
    pub fn finish_add_passkey(
        &mut self,
        st: &mut PortalState,
        who: &PortalPrincipal,
        proof: VerifiedAssertion,
        answer: &RegistrationAnswer<'_>,
        label: &str,
        rng: &dyn Rng,
        now: i64,
        addr: &str,
    ) -> Result<String, PortalError> {
        self.spend_addr(addr)?;
        Self::check_proof(st, who, &proof, now)?;
        self.register(st, answer, who.session_id(), label, false, rng, now)
            .map_err(|e| self.note_failure(e))
    }
}

// ------------------------------------------------- step-up (FT-466)

impl Portal {
    /// The credential id (base64url) of the passkey `who` signed in with: the
    /// only passkey a step-up offers and accepts.
    pub fn session_credential(st: &PortalState, who: &PortalPrincipal) -> Option<String> {
        st.sessions
            .iter()
            .find(|s| s.id == who.session_id())
            .and_then(|s| st.passkey(&s.passkey_id))
            .map(|p| p.credential_id.clone())
    }

    /// The short id (`Passkey.id`) of the passkey `who` signed in with: what
    /// a step-up's write records in the journal, never the credential id.
    pub fn session_passkey_id(st: &PortalState, who: &PortalPrincipal) -> Option<String> {
        st.sessions
            .iter()
            .find(|s| s.id == who.session_id())
            .and_then(|s| st.passkey(&s.passkey_id))
            .map(|p| p.id.clone())
    }

    /// Start a step-up for one action (see [`super::step_up`]). `action` is
    /// the digest TRON gave for the planned action. The challenge is bound
    /// to this session and that digest, and its bytes commit to the digest.
    pub fn begin_step_up(
        &mut self,
        st: &PortalState,
        who: &PortalPrincipal,
        action: &str,
        rng: &dyn Rng,
        now: i64,
        addr: &str,
    ) -> Result<Issued, PortalError> {
        self.spend_addr(addr)?;
        if !step_up::action_ok(action) {
            return Err(PortalError::NotFound);
        }
        if Self::session_credential(st, who).is_none() {
            return Err(PortalError::NeedsExistingPasskey);
        }
        let bytes = step_up::issue_bytes(&random48(rng), action);
        Ok(self.book.issue(
            &bytes,
            Purpose::StepUp,
            &step_up::binding(who.session_id(), action),
            now,
        ))
    }

    /// Check a step-up answer for `action`. Refused when the challenge is
    /// unknown or used (a replay), expired (stale), issued for another
    /// action or session, or answered by a passkey other than the one this
    /// session signed in with. The challenge is used up either way.
    pub fn finish_step_up(
        &mut self,
        st: &mut PortalState,
        who: &PortalPrincipal,
        action: &str,
        a: &AssertionAnswer<'_>,
        now: i64,
        addr: &str,
    ) -> Result<StepUp, PortalError> {
        self.spend_addr(addr)?;
        let Some(own) = Self::session_credential(st, who) else {
            let _ = self.book.take(
                a.challenge_id,
                Purpose::StepUp,
                &step_up::binding(who.session_id(), action),
                now,
            );
            return Err(PortalError::NeedsExistingPasskey);
        };
        let bind = step_up::binding(who.session_id(), action);
        let (i, v) = match self.assert_with(st, a, Purpose::StepUp, &bind, now) {
            Ok(x) => x,
            Err(e) => return Err(self.note_failure(e)),
        };
        let cid = st.passkeys[i].credential_id.clone();
        if !ct_eq(cid.as_bytes(), own.as_bytes()) {
            return Err(self.note_failure(PortalError::UnknownCredential));
        }
        let passkey_id = st.passkeys[i].id.clone();
        Ok(StepUp::new(
            who.session_id(),
            cid,
            passkey_id,
            action,
            v.at_ms(),
        ))
    }
}

// ------------------------------------- extension authorize (F-064.5)

/// The sign-in challenge binding for an extension authorize request: the
/// request's digest, so the tap approves that request and no other (and a
/// plain sign-in challenge, bound to "", cannot pass for one).
fn ext_binding(digest: &str) -> String {
    format!("ext-authorize:{digest}")
}

impl Portal {
    /// Start the passkey step for an extension authorize request. Open to
    /// anyone (the page is reached signed out), so it is a stateless
    /// sign-in challenge: a stranger's begin stores nothing. Rate limited per
    /// address like a sign-in.
    pub fn begin_ext_authorize(
        &mut self,
        req: &super::ext::AuthorizeRequest,
        rng: &dyn Rng,
        now: i64,
        addr: &str,
    ) -> Result<Issued, PortalError> {
        self.spend_addr(addr)?;
        let mut nonce = [0u8; 16];
        rng.fill(&mut nonce);
        Ok(self
            .signin
            .issue(&nonce, Purpose::SignIn, &ext_binding(&req.digest()), now))
    }

    /// Check the passkey answer for `req`. On success returns the short id
    /// of the passkey that approved it (the token records it, and dies with
    /// it). A failure counts like a failed sign-in.
    pub fn finish_ext_authorize(
        &mut self,
        st: &mut PortalState,
        req: &super::ext::AuthorizeRequest,
        a: &AssertionAnswer<'_>,
        now: i64,
        addr: &str,
    ) -> Result<String, PortalError> {
        self.spend_addr(addr)?;
        match self.assert_with(st, a, Purpose::SignIn, &ext_binding(&req.digest()), now) {
            Ok((i, _)) => Ok(st.passkeys[i].id.clone()),
            Err(e) => Err(self.note_failure(e)),
        }
    }
}
