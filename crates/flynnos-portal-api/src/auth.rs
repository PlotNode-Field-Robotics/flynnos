//! Sign-in for the Portal API: the flows of `flynnos_auth::portal_session`
//! put behind one object the routes call (Portal stage 2, FT-252 to FT-256).
//!
//! [`PortalAuth`] owns the session store (`auth/portal.json`), the in-memory
//! challenge state of [`Portal`], and the one thing the library leaves to the
//! HTTP layer: a place to keep a fresh re-check between the request that made
//! it and the request that uses it.
//!
//! Every method that reads or writes a store is blocking (a small JSON file
//! under the auth dir's lock, a write with fsync, no network). An async caller
//! runs it on the blocking pool, never on an async worker thread.
//!
//! Things a reviewer should check:
//!
//! 1. **Time.** `now` handed to the library never goes backwards and never
//!    stands still: it is the monotonic clock plus the largest lead the wall
//!    clock has had over it. A wall-clock step back cannot revive an expired
//!    session or challenge (FT-454; the stateless sign-in challenges keep
//!    their own high-water mark as well), and after a forward jump that is
//!    corrected everything still ages at the normal rate (FT-1516).
//! 2. **Proofs.** A re-check ([`VerifiedAssertion`]) is not `Clone`. It is kept
//!    here, one per session, and taken (removed) when a revoke or an add
//!    passkey uses it, whether or not that step then succeeds. It is bound to
//!    its session by the library and ages out after two minutes.
//! 3. **The writer.** Nothing here takes an identity from a request. A
//!    principal comes only from a valid session cookie.
//! 4. **Fail closed.** A store that cannot be read or is damaged is
//!    `Unavailable` (503); it never reads as "no sessions, no passkeys".

use crate::gate::{Access, Denied, Gate};
use flynnos_auth::portal_session::DAY_MS;
use flynnos_auth::portal_session::ext::{
    self as ext, AuthorizeParams, AuthorizeRequest, ExtError, ExtPrincipal, ExtRefusal, ExtScope,
    ExtStore, Minted, TokenRequest,
};
use flynnos_auth::portal_session::security::{self, SecurityPage};
use flynnos_auth::portal_session::{
    AssertionAnswer, LinkKind, OwnerPath, Portal, PortalConfig, PortalError, PortalPrincipal,
    PortalState, PortalStore, REAUTH_FRESH_MS, RegistrationAnswer, RequestCreds, SignedIn, StepUp,
    portal_cookie,
};
use flynnos_auth::store::StoreError;
use flynnos_auth::{AuthDir, Rng};
use flynnos_webauthn::{Issued, RelyingParty, VerifiedAssertion};
use http::{HeaderMap, header};
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

/// Milliseconds since the Unix epoch.
pub type Clock = Arc<dyn Fn() -> i64 + Send + Sync>;
/// Milliseconds since some fixed start; never goes back, whatever happens to
/// the wall clock.
type MonoClock = Arc<dyn Fn() -> i64 + Send + Sync>;
/// Where sign-in events are recorded: `(event, detail)`. Never given a secret.
pub type Audit = Arc<dyn Fn(&str, &str) + Send + Sync>;

/// The wall clock.
pub fn system_clock() -> Clock {
    Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
            .unwrap_or(0)
    })
}

fn monotonic_clock() -> MonoClock {
    let start = Instant::now();
    Arc::new(move || i64::try_from(start.elapsed().as_millis()).unwrap_or(i64::MAX))
}

/// The age past which no session lives, whatever its use (days). A suggestion
/// for Flynn to confirm or change, not a decision: the idle limit alone lets a
/// session that is used every month live forever.
pub const DEFAULT_ABSOLUTE_DAYS: u32 = 90;

/// Re-checks kept at most this many at once (one per live session anyway).
const MAX_PROOFS: usize = 64;

/// Signed-out calls on the blocking pool at once; one more waits its turn.
/// There is one owner, so real sign-ins need a handful, and the pool (512
/// threads by default) keeps nearly all of itself for file reads and the
/// session gate (FT-1790).
pub(crate) const MAX_SIGNED_OUT_CALLS: usize = 16;

/// How long a signed-out call waits for a slot before it is answered 503.
const SIGNED_OUT_WAIT_MS: u64 = 25_000;

#[derive(Debug)]
pub enum AuthError {
    /// The library refused (the code says why).
    Portal(PortalError),
    /// The store could not be read or written.
    Unavailable,
}

impl From<PortalError> for AuthError {
    fn from(e: PortalError) -> Self {
        AuthError::Portal(e)
    }
}

/// A started ceremony: the challenge, and the credential ids the browser is
/// told about (`allowCredentials` for a check, `excludeCredentials` for a new
/// passkey).
pub struct Started {
    pub issued: Issued,
    pub credential_ids: Vec<String>,
}

pub struct PortalAuth {
    pub(crate) dir: AuthDir,
    pub(crate) store: PortalStore,
    /// The extension's codes and tokens (`auth/ext.json`, F-064.5).
    ext: ExtStore,
    /// The extension ids Flynn registered (`[portal] extension_ids`).
    extensions: Vec<String>,
    portal: Mutex<Portal>,
    rp: RelyingParty,
    pub(crate) rng: Arc<dyn Rng>,
    clock: Clock,
    mono: MonoClock,
    /// The largest lead of the wall clock over `mono` seen so far.
    lead: AtomicI64,
    proofs: Mutex<HashMap<String, VerifiedAssertion>>,
    /// Slots for signed-out calls on the blocking pool (FT-1790).
    pub(crate) signed_out: Arc<tokio::sync::Semaphore>,
    /// [`SIGNED_OUT_WAIT_MS`]; a test shortens it.
    pub(crate) signed_out_wait_ms: AtomicU64,
    audit: Audit,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl PortalAuth {
    pub fn new(
        dir: AuthDir,
        cfg: PortalConfig,
        rng: Arc<dyn Rng>,
        clock: Clock,
        audit: Audit,
    ) -> PortalAuth {
        let rp = cfg.rp.clone();
        let portal = Portal::new(cfg, &*rng);
        PortalAuth {
            store: PortalStore::new(dir.clone()),
            ext: ExtStore::new(dir.clone()),
            extensions: Vec::new(),
            dir,
            portal: Mutex::new(portal),
            rp,
            rng,
            clock,
            mono: monotonic_clock(),
            lead: AtomicI64::new(i64::MIN),
            proofs: Mutex::new(HashMap::new()),
            signed_out: Arc::new(tokio::sync::Semaphore::new(MAX_SIGNED_OUT_CALLS)),
            signed_out_wait_ms: AtomicU64::new(SIGNED_OUT_WAIT_MS),
            audit,
        }
    }

    /// The daemon's way in: sign-in for the host `host` (the first name in
    /// `[portal] hosts`), over HTTPS on that name, with the OS random source
    /// and the wall clock. Fails on a name that cannot be a relying party.
    pub fn for_host(dir: AuthDir, host: &str, audit: Audit) -> Result<PortalAuth, String> {
        let rp = RelyingParty::new(host, &format!("https://{host}"))
            .map_err(|e| format!("{host} cannot be the sign-in host: {e}"))?;
        let mut cfg = PortalConfig::new(rp);
        // A suggestion, not a decision: whatever the idle limit, no session
        // lives past this age and the person signs in again.
        cfg.absolute_ms = Some(i64::from(DEFAULT_ABSOLUTE_DAYS) * DAY_MS);
        Ok(PortalAuth::new(
            dir,
            cfg,
            Arc::new(flynnos_auth::OsRng),
            system_clock(),
            audit,
        ))
    }

    /// Tests drive the monotonic clock too.
    #[cfg(test)]
    pub(crate) fn with_monotonic(mut self, mono: MonoClock) -> PortalAuth {
        self.mono = mono;
        self
    }

    /// The browser extension ids that may ask for a token (F-064.5). None
    /// registered: every authorize request is refused.
    pub fn with_extensions(mut self, ids: Vec<String>) -> PortalAuth {
        self.extensions = ids;
        self
    }

    /// The absolute session age in force, in milliseconds.
    pub fn absolute_ms(&self) -> Option<i64> {
        lock(&self.portal).config().absolute_ms
    }

    /// The session limits in force (idle and absolute), for the approval
    /// device check: a stored session past them is not signed in.
    pub(crate) fn session_limits(&self) -> flynnos_auth::approval::SessionLimits {
        flynnos_auth::approval::SessionLimits::of(lock(&self.portal).config())
    }

    pub fn rp(&self) -> &RelyingParty {
        &self.rp
    }

    /// The time to hand the library: at least the wall clock, never less than
    /// an earlier answer, and always moving on with the monotonic clock.
    pub(crate) fn now(&self) -> i64 {
        let wall = (self.clock)();
        let mono = (self.mono)();
        let lead = wall.saturating_sub(mono);
        let lead = self.lead.fetch_max(lead, Ordering::SeqCst).max(lead);
        mono.saturating_add(lead)
    }

    pub(crate) fn note(&self, event: &str, detail: &str) {
        (self.audit)(event, detail);
    }

    pub(crate) fn read(&self) -> Result<PortalState, AuthError> {
        self.store.read().map_err(|e| self.unavailable(&e))
    }

    fn unavailable(&self, e: &StoreError) -> AuthError {
        self.note("store_error", &e.to_string());
        AuthError::Unavailable
    }

    /// Read-modify-write the session store. What `f` changed is saved even
    /// when it returns an error (a burned try on an enrol link must stick).
    fn update<R>(
        &self,
        f: impl FnOnce(&mut PortalState) -> Result<R, PortalError>,
    ) -> Result<R, AuthError> {
        match self.store.update(f) {
            Ok(r) => r.map_err(AuthError::Portal),
            Err(e) => Err(self.unavailable(&e)),
        }
    }

    fn put_proof(&self, session_id: &str, proof: VerifiedAssertion, now: i64) {
        let mut p = lock(&self.proofs);
        p.retain(|_, v| (0..=REAUTH_FRESH_MS).contains(&(now - v.at_ms())));
        if p.len() >= MAX_PROOFS
            && let Some(k) = p.keys().next().cloned()
        {
            p.remove(&k);
        }
        p.insert(session_id.to_string(), proof);
    }

    fn take_proof(&self, session_id: &str) -> Result<VerifiedAssertion, AuthError> {
        lock(&self.proofs)
            .remove(session_id)
            .ok_or(AuthError::Portal(PortalError::NeedsExistingPasskey))
    }

    // ------------------------------------------------------------- links

    /// Mint a one-time enrol link (the owner CLI's `portal-enrol-link`). The
    /// [`OwnerPath`] proves the caller is the root-only owner socket; no HTTP
    /// route has one. `revoke_other_passkeys` matters for recovery links only.
    pub fn mint_link(
        &self,
        owner: &OwnerPath,
        kind: LinkKind,
        revoke_other_passkeys: bool,
    ) -> Result<String, AuthError> {
        let now = self.now();
        let p = lock(&self.portal);
        let r = self.update(|st| {
            p.mint_enrol_link(owner, st, &*self.rng, kind, revoke_other_passkeys, now)
        });
        match &r {
            Ok(_) => self.note(
                "enrol_link_minted",
                &format!("kind={kind:?} revoke_others={revoke_other_passkeys}"),
            ),
            Err(AuthError::Portal(e)) => self.note("enrol_link_refused", e.code()),
            Err(AuthError::Unavailable) => {}
        }
        r
    }

    // ------------------------------------------------------------ sign in

    pub fn signin_begin(&self, addr: &str) -> Result<Started, AuthError> {
        let st = self.read()?;
        let issued = lock(&self.portal).begin_signin(&*self.rng, self.now(), addr)?;
        Ok(Started {
            issued,
            credential_ids: Portal::credential_ids(&st),
        })
    }

    pub fn signin_finish(
        &self,
        a: &AssertionAnswer<'_>,
        old_cookie: Option<&str>,
        addr: &str,
    ) -> Result<SignedIn, AuthError> {
        let now = self.now();
        let mut p = lock(&self.portal);
        let r = self.update(|st| p.finish_signin(st, a, old_cookie, &*self.rng, now, addr));
        match &r {
            Ok(s) => self.note(
                "signin",
                &format!("ok session={} from={addr}", s.session_id),
            ),
            Err(AuthError::Portal(e)) => {
                self.note("signin_failed", &format!("{} from={addr}", e.code()));
            }
            Err(AuthError::Unavailable) => {}
        }
        r
    }

    // -------------------------------------------------------------- enrol

    pub fn enrol_begin(&self, link: &str, addr: &str) -> Result<Started, AuthError> {
        let st = self.read()?;
        let issued = lock(&self.portal).begin_enrol(&st, link, &*self.rng, self.now(), addr)?;
        Ok(Started {
            issued,
            credential_ids: Portal::credential_ids(&st),
        })
    }

    pub fn enrol_finish(
        &self,
        link: &str,
        answer: &RegistrationAnswer<'_>,
        label: &str,
        addr: &str,
    ) -> Result<SignedIn, AuthError> {
        let now = self.now();
        let mut p = lock(&self.portal);
        let r = self.update(|st| p.finish_enrol(st, link, answer, label, &*self.rng, now, addr));
        match &r {
            Ok(s) => self.note("enrol", &format!("ok session={} from={addr}", s.session_id)),
            Err(AuthError::Portal(e)) => {
                self.note("enrol_failed", &format!("{} from={addr}", e.code()));
            }
            Err(AuthError::Unavailable) => {}
        }
        r
    }

    // ----------------------------------------------------- re-check, add

    pub fn reauth_begin(&self, who: &PortalPrincipal, addr: &str) -> Result<Started, AuthError> {
        let st = self.read()?;
        let issued = lock(&self.portal).begin_reauth(&st, who, &*self.rng, self.now(), addr)?;
        Ok(Started {
            issued,
            credential_ids: Portal::credential_ids(&st),
        })
    }

    /// Check the answer and keep the proof for this session's next revoke or
    /// add. Replaces an older proof of the same session.
    pub fn reauth_finish(
        &self,
        who: &PortalPrincipal,
        a: &AssertionAnswer<'_>,
        addr: &str,
    ) -> Result<(), AuthError> {
        let now = self.now();
        // the portal lock is let go before the proof shelf is touched: the
        // two are never held together in this order (add_begin takes the
        // shelf first)
        let r = {
            let mut p = lock(&self.portal);
            self.update(|st| p.finish_reauth(st, who, a, now, addr))
        };
        match r {
            Ok(v) => {
                self.put_proof(who.session_id(), v, now);
                Ok(())
            }
            Err(e) => {
                if let AuthError::Portal(pe) = &e {
                    self.note("reauth_failed", &format!("{} from={addr}", pe.code()));
                }
                Err(e)
            }
        }
    }

    // ------------------------------------------------- step-up (FT-466)

    /// The short id (`Passkey.id`) of the passkey `who` signed in with: the
    /// one a step-up offers and accepts, and the one its write records.
    pub fn step_up_passkey_id(&self, who: &PortalPrincipal) -> Result<String, AuthError> {
        let st = self.read()?;
        Portal::session_passkey_id(&st, who)
            .ok_or(AuthError::Portal(PortalError::NeedsExistingPasskey))
    }

    /// The credential id of the passkey `who` signed in with.
    pub fn step_up_credential(&self, who: &PortalPrincipal) -> Result<String, AuthError> {
        let st = self.read()?;
        Portal::session_credential(&st, who)
            .ok_or(AuthError::Portal(PortalError::NeedsExistingPasskey))
    }

    /// Start a step-up for the action digest `action` (TRON's, for a plan
    /// this session just made). Only the session's own passkey is offered.
    pub fn step_up_begin(
        &self,
        who: &PortalPrincipal,
        action: &str,
        addr: &str,
    ) -> Result<Started, AuthError> {
        let st = self.read()?;
        let issued =
            lock(&self.portal).begin_step_up(&st, who, action, &*self.rng, self.now(), addr)?;
        Ok(Started {
            issued,
            credential_ids: Portal::session_credential(&st, who).into_iter().collect(),
        })
    }

    /// Check a step-up answer for `action`. The proof goes straight back to
    /// the caller, which uses it at once for that one action; nothing is
    /// kept here.
    pub fn step_up_finish(
        &self,
        who: &PortalPrincipal,
        action: &str,
        a: &AssertionAnswer<'_>,
        addr: &str,
    ) -> Result<StepUp, AuthError> {
        let now = self.now();
        let r = {
            let mut p = lock(&self.portal);
            self.update(|st| p.finish_step_up(st, who, action, a, now, addr))
        };
        match &r {
            Ok(_) => self.note("step_up", &format!("session={}", who.session_id())),
            Err(AuthError::Portal(pe)) => {
                self.note("step_up_failed", &format!("{} from={addr}", pe.code()));
            }
            Err(AuthError::Unavailable) => {}
        }
        r
    }

    /// The time the step-up checks use (see [`PortalAuth::now`]).
    pub fn now_ms(&self) -> i64 {
        self.now()
    }

    pub fn add_begin(&self, who: &PortalPrincipal, addr: &str) -> Result<Started, AuthError> {
        let st = self.read()?;
        let now = self.now();
        let issued = {
            let proofs = lock(&self.proofs);
            let proof = proofs
                .get(who.session_id())
                .ok_or(AuthError::Portal(PortalError::NeedsExistingPasskey))?;
            lock(&self.portal).begin_add_passkey(&st, who, proof, &*self.rng, now, addr)?
        };
        Ok(Started {
            issued,
            credential_ids: Portal::credential_ids(&st),
        })
    }

    /// Verify the new passkey and store it; uses up the proof. Returns the
    /// new passkey's id.
    pub fn add_finish(
        &self,
        who: &PortalPrincipal,
        answer: &RegistrationAnswer<'_>,
        label: &str,
        addr: &str,
    ) -> Result<String, AuthError> {
        let proof = self.take_proof(who.session_id())?;
        let now = self.now();
        let mut p = lock(&self.portal);
        let r = self.update(|st| {
            p.finish_add_passkey(st, who, proof, answer, label, &*self.rng, now, addr)
        });
        if r.is_ok() {
            self.note("passkey_added", &format!("session={}", who.session_id()));
        }
        r
    }

    // ----------------------------------------------- the security page

    pub fn page(&self, who: &PortalPrincipal) -> Result<SecurityPage, AuthError> {
        let ps = self.read()?;
        let grants = self.dir.read().map_err(|e| self.unavailable(&e))?;
        let mut page = security::security_page(&ps, &grants, who.session_id());
        // a damaged extension file must not hide the page that revokes things:
        // log it and show no extension rows (token checks still fail closed)
        match self.ext.read() {
            Ok(es) => page.extensions = ext::rows(&es, self.now()),
            Err(e) => {
                let _ = self.unavailable(&e);
            }
        }
        Ok(page)
    }

    pub fn sign_out(&self, cookie: &str, who: &PortalPrincipal) -> Result<(), AuthError> {
        lock(&self.proofs).remove(who.session_id());
        self.update(|st| Ok(security::sign_out(st, cookie)))?;
        self.note("signout", &format!("session={}", who.session_id()));
        Ok(())
    }

    pub fn sign_out_everywhere(&self) -> Result<usize, AuthError> {
        lock(&self.proofs).clear();
        let n = self.update(|st| Ok(security::sign_out_everywhere(st)))?;
        self.note("signout_everywhere", &format!("sessions={n}"));
        Ok(n)
    }

    /// End another session (or this one) by its listed id. A cookie is enough.
    pub fn revoke_session(&self, id: &str) -> Result<(), AuthError> {
        let gone = self.update(|st| Ok(security::revoke_session(st, id)))?;
        if gone {
            lock(&self.proofs).remove(id);
            self.note("session_revoked", &format!("session={id}"));
            Ok(())
        } else {
            Err(AuthError::Portal(PortalError::NotFound))
        }
    }

    /// Needs a fresh re-check from [`PortalAuth::reauth_finish`], used up here.
    pub fn revoke_passkey(&self, who: &PortalPrincipal, id: &str) -> Result<(), AuthError> {
        let proof = self.take_proof(who.session_id())?;
        let now = self.now();
        self.update(|st| security::revoke_passkey(st, who, proof, id, now))?;
        self.note("passkey_revoked", &format!("passkey={id}"));
        Ok(())
    }

    /// Needs a fresh re-check, used up here.
    pub fn revoke_token(&self, who: &PortalPrincipal, id: &str) -> Result<(), AuthError> {
        let proof = self.take_proof(who.session_id())?;
        let now = self.now();
        let ps = self.read()?;
        let (r, _) = self
            .dir
            .update(|g| security::revoke_token(&ps, g, who, proof, id, now))
            .map_err(|e| self.unavailable(&e))?;
        if r? {
            self.note("token_revoked", &format!("grant={id}"));
            Ok(())
        } else {
            Err(AuthError::Portal(PortalError::NotFound))
        }
    }
}

// ------------------------------------------- the extension (F-064.5)

/// Why a token request failed.
#[derive(Debug)]
pub enum ExtFail {
    /// The request was refused (the OAuth code says why).
    Ext(ExtError),
    /// The store could not be read or written.
    Unavailable,
}

/// Why an extension call was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtDenied {
    Refused(ExtRefusal),
    /// The store cannot be read: fail closed (503).
    Unavailable,
}

impl PortalAuth {
    /// The registered extension ids.
    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }

    /// Is `origin` the origin of a registered extension?
    pub fn extension_origin_ok(&self, origin: &str) -> bool {
        origin
            .strip_prefix("chrome-extension://")
            .is_some_and(|id| self.extensions.iter().any(|e| e == id))
    }

    /// Check an authorize request's fields.
    pub fn ext_request(&self, p: &AuthorizeParams<'_>) -> Result<AuthorizeRequest, ExtError> {
        let r = AuthorizeRequest::check(p, &self.extensions);
        if let Err(e) = &r {
            self.note("ext_authorize_refused", e.code());
        }
        r
    }

    /// Start the passkey tap for `req` (open to anyone, like a sign-in).
    pub fn ext_authorize_begin(
        &self,
        req: &AuthorizeRequest,
        addr: &str,
    ) -> Result<Started, AuthError> {
        let issued = lock(&self.portal).begin_ext_authorize(req, &*self.rng, self.now(), addr)?;
        Ok(Started {
            issued,
            credential_ids: Vec::new(),
        })
    }

    /// Check the tap and mint the one-time code. Returns the address to send
    /// the browser to (the extension's own, with the code and `state`).
    pub fn ext_authorize_finish(
        &self,
        req: &AuthorizeRequest,
        a: &AssertionAnswer<'_>,
        addr: &str,
    ) -> Result<String, AuthError> {
        let now = self.now();
        let passkey = {
            let mut p = lock(&self.portal);
            self.update(|st| p.finish_ext_authorize(st, req, a, now, addr))
        };
        let passkey = match passkey {
            Ok(id) => id,
            Err(e) => {
                if let AuthError::Portal(pe) = &e {
                    self.note(
                        "ext_authorize_failed",
                        &format!("{} from={addr}", pe.code()),
                    );
                }
                return Err(e);
            }
        };
        let code = self
            .ext
            .update(|st| ext::mint_code(st, req, &passkey, &*self.rng, now))
            .map_err(|e| self.unavailable(&e))?;
        self.note(
            "ext_authorized",
            &format!(
                "client={} scopes={} passkey={passkey}",
                req.client_id(),
                ext::scope_string(req.scopes())
            ),
        );
        Ok(req.redirect_with_code(&code))
    }

    /// Trade a code for a token. The value is in the result once; it is
    /// never logged.
    pub fn ext_token(&self, req: &TokenRequest<'_>) -> Result<Minted, ExtFail> {
        let now = self.now();
        let r = self
            .ext
            .update(|st| ext::exchange(st, req, &self.extensions, &*self.rng, now))
            .map_err(|e| {
                self.unavailable(&e);
                ExtFail::Unavailable
            })?;
        match &r {
            Ok(m) => self.note(
                "ext_token",
                &format!(
                    "token={} client={} scopes={}",
                    m.id,
                    m.client_id,
                    ext::scope_string(&m.scopes)
                ),
            ),
            Err(e) => self.note("ext_token_refused", e.code()),
        }
        r.map_err(ExtFail::Ext)
    }

    /// Check an extension call's token for the scope its route needs. Reads
    /// the store on every call, so a revoke takes effect at once.
    pub fn ext_check(&self, token: &str, need: ExtScope) -> Result<ExtPrincipal, ExtDenied> {
        let es = self.ext.read().map_err(|e| {
            self.unavailable(&e);
            ExtDenied::Unavailable
        })?;
        let ps = self.read().map_err(|_| ExtDenied::Unavailable)?;
        ext::check(&es, &ps, &self.extensions, token, need, self.now()).map_err(ExtDenied::Refused)
    }

    /// Revoke one extension token from the security page. A session is
    /// enough: revoking only takes access away.
    pub fn ext_revoke(&self, id: &str) -> Result<(), AuthError> {
        let gone = self
            .ext
            .update(|st| ext::revoke(st, id))
            .map_err(|e| self.unavailable(&e))?;
        if gone {
            self.note("ext_token_revoked", &format!("token={id}"));
            Ok(())
        } else {
            Err(AuthError::Portal(PortalError::NotFound))
        }
    }

    /// Revoke every extension token (and any waiting code).
    pub fn ext_revoke_all(&self) -> Result<usize, AuthError> {
        let n = self
            .ext
            .update(ext::revoke_all)
            .map_err(|e| self.unavailable(&e))?;
        self.note("ext_tokens_revoked", &format!("tokens={n}"));
        Ok(n)
    }
}

/// The two request headers that carry credentials. Several `Cookie` lines
/// (HTTP/2 clients split them) are joined as one. An `Authorization` header
/// that is not text still counts as present, so it is refused.
pub(crate) fn creds_of(headers: &HeaderMap) -> (Option<String>, Option<String>) {
    let cookies: Vec<&str> = headers
        .get_all(header::COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap_or(""))
        .collect();
    let cookie = (!cookies.is_empty()).then(|| cookies.join("; "));
    let auth = headers
        .get(header::AUTHORIZATION)
        .map(|v| v.to_str().unwrap_or("").to_string());
    (cookie, auth)
}

impl Gate for PortalAuth {
    fn check(&self, headers: &HeaderMap) -> Result<Access, Denied> {
        self.gate(headers, true)
    }

    fn peek(&self, headers: &HeaderMap) -> Result<Access, Denied> {
        self.gate(headers, false)
    }
}

impl PortalAuth {
    /// The one check behind [`Gate::check`] and [`Gate::peek`]; `touch` false
    /// never writes the store and never asks for a renewing cookie.
    fn gate(&self, headers: &HeaderMap, touch: bool) -> Result<Access, Denied> {
        let (cookie, auth) = creds_of(headers);
        let creds = RequestCreds {
            cookie: cookie.as_deref(),
            authorization: auth.as_deref(),
        };
        let value = portal_cookie(&creds).map_err(Denied::SignIn)?.to_string();
        let st = self.read().map_err(|_| Denied::Unavailable)?;
        let now = self.now();
        let a = lock(&self.portal)
            .authenticate(&st, &creds, now)
            .map_err(Denied::SignIn)?;
        let mut set_cookie = None;
        if touch && a.touch {
            // slide the idle limit and re-send the cookie; a failed write is
            // not a failed request, the next one tries again
            let sid = a.principal.session_id().to_string();
            let p = lock(&self.portal);
            if self
                .store
                .update(|st| p.touch(st, &sid, now))
                .is_ok_and(|touched| touched)
            {
                set_cookie = Some(p.renew_cookie(&value));
            }
        }
        Ok(Access {
            principal: a.principal,
            set_cookie,
            cookie: value,
        })
    }
}

/// Cookie value of a request that already passed the gate.
pub(crate) fn old_cookie(headers: &HeaderMap) -> Option<String> {
    use flynnos_auth::portal_session::principal::{CookieLookup, find_cookie};
    let (cookie, _) = creds_of(headers);
    match find_cookie(cookie.as_deref()?) {
        CookieLookup::One(v) => Some(v.to_string()),
        _ => None,
    }
}
