//! Remote MCP authorization for FlynnOS (design: `docs/design/remote-mcp.md`).
//!
//! The pure parts of the OAuth authorization server and resource-server check
//! that GRID serves on `[remote]`: no HTTP here, so every rule is unit-tested
//! with an injected clock (`now` in milliseconds) and an injected [`Rng`].
//!
//! - [`scope`]: the scope registry and [`ScopeSet`]. No scope grants owner-only
//!   actions.
//! - [`client`]: the client allowlist (one entry per app, pinned, never
//!   fetched) and redirect matching (exact, or any port for loopback).
//! - [`secret`]: opaque tokens, their SHA-256 hashes, PKCE S256.
//! - [`pin`]: the owner PIN as an Argon2id hash.
//! - [`state`]: the grant store's contents and its JSON form.
//! - [`engine`]: the OAuth state machine over [`State`]: consent, PIN
//!   approval and lockout, codes, tokens, refresh rotation with grace,
//!   revocation and the access check.
//! - [`store`]: the auth dir on disk (0700), atomic writes under a file lock.
//! - [`limit`]: token buckets for rate limits.
//! - [`portal_session`]: Portal sign-in (passkeys, `__Host-session` cookie
//!   sessions, enrol and recovery links, route guards, the security page's
//!   data). A second file in the auth dir (`portal.json`).
//! - [`leak_scan`]: a scan for token-shaped strings in API responses (M6).

#![forbid(unsafe_code)]

pub mod approval;
pub mod client;
pub mod engine;
pub mod leak_scan;
pub mod limit;
pub mod pin;
pub mod portal_session;
pub mod scope;
pub mod secret;
pub mod state;
pub mod store;

pub use client::ClientConfig;
pub use engine::Engine;
pub use scope::ScopeSet;
pub use state::State;
pub use store::AuthDir;

/// Access tokens live one hour.
pub const ACCESS_TTL_MS: i64 = 60 * 60 * 1000;
/// A refresh token lives 30 days from its issue; every use rotates it.
pub const REFRESH_TTL_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Authorization codes live 60 seconds and are single use.
pub const CODE_TTL_MS: i64 = 60 * 1000;
/// A consent request (the page waiting for the PIN) lives 5 minutes.
pub const CONSENT_TTL_MS: i64 = 5 * 60 * 1000;
/// Wrong PINs one consent request may take before it dies.
pub const CONSENT_TRIES: u32 = 5;
/// Consent requests open at once. When full, a new one takes the place of the
/// busiest network's oldest, so strangers cannot use them all up. Up to
/// [`PIN_FAILURES_TO_LOCK`] requests whose PIN was tried are held on top.
pub const MAX_OPEN_CONSENTS: usize = 64;
/// Consent requests one source address may have open; one more replaces its
/// own oldest.
pub const MAX_OPEN_CONSENTS_PER_SOURCE: usize = 2;
/// The previous refresh token may be reused this long after a rotation...
pub const REFRESH_GRACE_MS: i64 = 30 * 1000;
/// ...and at most this many times (a client retrying after a lost response).
pub const REFRESH_GRACE_REUSES: u32 = 3;
/// Wrong PINs (across all requests, counted before each check) that lock the
/// PIN. Only `flynnosd grants unlock` (or `set-pin`) unlocks it.
pub const PIN_FAILURES_TO_LOCK: u32 = 5;
/// Wrong PINs from one source address that block it from `/authorize*`
/// until `grants unlock`.
pub const SOURCE_WRONG_PINS_TO_BLOCK: u32 = 3;
/// Consent pages one source address may open per hour; one more blocks it.
pub const SOURCE_CONSENTS_PER_HOUR: u32 = 10;
/// The default absolute lifetime of a grant (`grant_max_days`).
pub const DEFAULT_GRANT_MAX_DAYS: u32 = 365;
pub const DAY_MS: i64 = 24 * 60 * 60 * 1000;
/// Remote agent names start with this; local clients may not use it.
pub const REMOTE_PREFIX: &str = "remote-";
/// The label of a client's first grant.
pub const DEFAULT_LABEL: &str = "main";
/// Retired refresh-token hashes kept per grant, to recognise an old token's
/// reuse (and revoke the grant) rather than treat it as unknown.
pub const RETIRED_KEEP: usize = 64;
/// Access tokens kept per grant (live ones; the oldest go first).
pub const ACCESS_KEEP: usize = 8;
/// Source addresses remembered at once (blocked ones are kept first).
pub const MAX_SOURCES: usize = 1024;
/// The longest `scope` parameter accepted.
pub const MAX_SCOPE_PARAM: usize = 512;
/// Revoked grants stay listed this long, then are dropped.
pub const REVOKED_KEEP_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// Source of secrets.
pub trait Rng: Send + Sync {
    fn fill(&self, buf: &mut [u8]);
}

/// Reads `/dev/urandom` (Linux and macOS). Fails closed: a short read panics
/// rather than hand out a guessable token.
pub struct OsRng;
impl Rng for OsRng {
    fn fill(&self, buf: &mut [u8]) {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(buf))
            .expect("the OS random source is readable");
    }
}

/// Predictable bytes, for tests only.
#[cfg(any(test, feature = "test-util"))]
#[derive(Default)]
pub struct CounterRng(std::sync::atomic::AtomicU64);
#[cfg(any(test, feature = "test-util"))]
impl Rng for CounterRng {
    fn fill(&self, buf: &mut [u8]) {
        let n = self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let nb = n.to_le_bytes();
        for (i, b) in buf.iter_mut().enumerate() {
            *b = nb[i % 8] ^ (i as u8).wrapping_mul(37);
        }
    }
}
