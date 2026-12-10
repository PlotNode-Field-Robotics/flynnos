//! Portal sign-in: passkeys, sessions, enrol and recovery, who-did-it, and the
//! security page's data (Portal stage 2: M2, M3 session half, M5, M6, S-should-1).
//!
//! Pure library: no HTTP, no routes (those live in the Portal API crate and
//! call these functions). Time is `now` in milliseconds, randomness is an
//! [`Rng`](crate::Rng), the passkey check is `flynnos-webauthn`.
//!
//! - [`model`]: the stored state (`auth/portal.json`, format 1).
//! - [`store`]: that file under the auth dir's lock.
//! - [`service`]: [`Portal`], every flow (sign in, enrol, add, sessions).
//! - [`principal`]: who is asking, and the two route guards.
//! - [`security`]: the security page's rows and the revoke actions.
//! - [`step_up`]: a fresh passkey check that approves one action as Flynn.
//! - [`ext`]: the browser extension's short-lived scoped token (F-064.5).
//!
//! Invariants a reviewer should check (each has a test):
//!
//! 1. Session cookies and enrol links are random 256-bit values; only their
//!    SHA-256 is stored. A new session id is made at every sign-in and the
//!    presented old one is dropped (rotation).
//! 2. The cookie is `__Host-session` with `Secure; HttpOnly; SameSite=Strict;
//!    Path=/`, no `Domain`.
//! 3. A session dies after `idle` without use (30 days by default).
//! 4. The first passkey needs a one-time enrol link that only the owner path
//!    can mint ([`OwnerPath`]); it works only while no passkey exists.
//! 5. Every later passkey needs a fresh, single-use assertion from an
//!    existing passkey ([`Portal::finish_reauth`] gives the proof;
//!    [`Portal::finish_add_passkey`] consumes it). A browser-made passkey
//!    with no assertion adds nothing.
//! 6. Recovery is an owner-minted link of kind `Recovery`. It enrols a
//!    passkey and signs every other session out. It approves nothing: a
//!    session is never an approval (approvals run their own fresh ceremony).
//! 7. Portal routes accept only the cookie, agent routes only the bearer
//!    token; the writer name is decided from the credential alone.
//! 8. Sign-in work is rate limited per client address (spent on every call;
//!    the key is the real client IP from Caddy, see [`client_key`]) and
//!    overall (spent only by failed finishes, so strangers cannot lock Flynn
//!    out). Enrol links are checked before anything is spent. The limiter
//!    clock is monotonic.
//! 9. Strangers cannot push Flynn's pending challenge out. Sign-in
//!    challenges are stateless (an in-memory HMAC key; a stranger's begin
//!    stores nothing); registration and re-check challenges live in a
//!    separate book that only a valid enrol link or a live session can reach.
//! 10. Revoking a passkey or an agent token needs a fresh passkey check bound
//!     to the session; sign out everywhere needs only the cookie.
//! 11. Nothing the security page returns is token-shaped ([`leak_scan`]).
//! 12. A session is never the owner. A step-up ([`step_up`]) is a fresh,
//!     single-use, user-verified assertion by the session's own passkey,
//!     bound to one action's digest; it approves that action and nothing
//!     else (FT-466).
//! 13. An extension token (`fos_xt_`, [`ext`]) is minted only after a
//!     passkey tap bound to that exact request, lives 30 minutes, is stored
//!     only as its SHA-256, carries only its scopes, and works only on the
//!     extension routes ([`ext_bearer`]): never as a session or an agent.
//!
//! The HTTP stage must request attestation `"none"` and user verification
//! `"required"` from the browser (see `flynnos-webauthn`), and pass Caddy's
//! whole `X-Forwarded-For` value to [`client_key`] with the TCP peer.

pub mod ext;
pub mod model;
pub mod principal;
pub mod security;
pub mod service;
pub mod step_up;
pub mod store;

pub use model::{EnrolLink, LinkKind, Passkey, PortalState, Session};
pub use principal::{
    AgentPrincipal, PortalPrincipal, Principal, RequestCreds, Role, RouteRefusal, Stamp,
    agent_bearer, ext_bearer, portal_cookie,
};
pub use service::{
    AssertionAnswer, Authenticated, OwnerPath, Portal, PortalConfig, PortalError,
    RegistrationAnswer, SignedIn, client_key,
};
pub use step_up::{STEP_UP_TTL_MS, StepUp};
pub use store::PortalStore;

/// The session cookie's name. The `__Host-` prefix makes browsers require
/// `Secure`, `Path=/` and no `Domain`, so only this exact host can set it.
pub const COOKIE_NAME: &str = "__Host-session";
/// Portal session secrets start with this (agent tokens use `fos_at_`...).
pub const PORTAL_SESSION: &str = "fos_ps_";
/// Enrol link secrets start with this.
pub const ENROL_LINK: &str = "fos_el_";

pub const DAY_MS: i64 = crate::DAY_MS;
/// Idle limit default: a session unused this long ends.
pub const DEFAULT_IDLE_DAYS: u32 = 30;
/// An enrol link lives 15 minutes.
pub const ENROL_LINK_TTL_MS: i64 = 15 * 60 * 1000;
/// A failed enrol attempt count at which the link dies.
pub const MAX_LINK_TRIES: u32 = 5;
/// Enrol links open at once, at most.
pub const MAX_LINKS: usize = 5;
/// Passkeys and sessions kept, at most.
pub const MAX_PASSKEYS: usize = 10;
pub const MAX_SESSIONS: usize = 50;
/// How fresh a re-check assertion must be to add a passkey.
pub const REAUTH_FRESH_MS: i64 = 2 * 60 * 1000;
/// `last_seen` is rewritten (and the cookie re-sent) at most this often.
pub const TOUCH_EVERY_MS: i64 = 60 * 60 * 1000;

/// The `Set-Cookie` value that starts or renews a session.
pub fn set_cookie(secret: &str, max_age_s: i64) -> String {
    format!(
        "{COOKIE_NAME}={secret}; Max-Age={max_age_s}; Path=/; Secure; HttpOnly; SameSite=Strict"
    )
}

/// The `Set-Cookie` value that ends the session in the browser.
pub fn clear_cookie() -> String {
    format!("{COOKIE_NAME}=; Max-Age=0; Path=/; Secure; HttpOnly; SameSite=Strict")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookie_attributes() {
        let c = set_cookie("fos_ps_x", 100);
        for want in [
            "__Host-session=fos_ps_x",
            "Secure",
            "HttpOnly",
            "SameSite=Strict",
            "Path=/",
        ] {
            assert!(c.contains(want), "{c}");
        }
        assert!(!c.contains("Domain"), "__Host- forbids Domain");
        assert!(clear_cookie().contains("Max-Age=0"));
        assert!(clear_cookie().starts_with("__Host-session=;"));
    }
}

#[cfg(test)]
mod flow_tests;
