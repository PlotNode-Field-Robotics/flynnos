//! Pushing to Kora: signed batches over HTTPS (ureq, rustls on ring, no
//! openssl), with backoff, and the gate in front of `tentacle-act`.
//!
//! **The batch contract** is Kora's ingest. [`Batch`], its caps and its
//! shape check live in `kora_core::batch`, so the Tentacle and Kora share
//! one type (FT-815); a test still checks the field set against a copy of
//! Kora's shape.
//!
//! * `POST <kora.url>/kora/v1/ingest`, `Content-Type: application/json`;
//! * headers `Kora-Key: <device public key, 64 hex>` and
//!   `Kora-Signature: <128 hex>`: ed25519 over [`BATCH_DOMAIN`] followed by
//!   the exact body bytes;
//! * body `{v, device, batch_id, sent_ms, events, heartbeats, would_haves}`
//!   (Kora refuses unknown fields), within [`MAX_BODY`], [`MAX_EVENTS`],
//!   [`MAX_HEARTBEATS`] and [`MAX_WOULD_HAVES`];
//! * `batch_id` is fixed when a batch is first sealed and recorded in the
//!   spool, so retries and restarts resend it under the same id and Kora
//!   takes it once;
//! * replies: 2xx (`{accepted, plans, mode}` or `{duplicate: true}`) is
//!   delivered; 403 (device unknown, waiting or refused) keeps the spool
//!   and waits long; 429 waits for `Retry-After`; 413 halves the batch, and
//!   when the batch is already down to one item that one item is dropped
//!   with a self-event and the pusher backs off (no hot loop); anything
//!   else retries with backoff;
//! * a Kora that cannot be reached, answers 502 or 504, or answers 503 as
//!   her proxy or as `restarting`, is tried again at most
//!   [`AWAY_MAX_WAIT_MS`] apart, spread so that devices do not all arrive
//!   together, or after her `Retry-After`. A TLS failure and a 503 with
//!   another error word of hers are not that. The log says nothing of an
//!   outage until it has lasted [`AWAY_QUIET_MS`], or tries have failed for
//!   [`AWAY_FLAP_MS`] of [`AWAY_WINDOW_MS`], then at most one line every
//!   [`PUSH_LOG_REPEAT_MS`] (FT-1376);
//! * a probe's `batch_id` names its item, so an item whose answer was lost
//!   is not taken twice;
//! * a clock refusal (`error: "clock_skew"`, or an older Kora's 400 about
//!   `sent_ms`) keeps everything and retries with backoff. `sent_ms` is
//!   stamped, and the batch signed, at every send, so a kept batch goes
//!   through once the clock is right;
//! * any other 400 always backs off (FT-1570). The batch is halved until
//!   the refused item is alone, then that item is **parked**: it stays in
//!   the spool, out of the batches. After [`PARK_LIMIT`] of one shape (kind
//!   and source) are parked with none of that shape delivered in between,
//!   the shape is held and its items are left out too. Now and then, one at
//!   a time, a held or parked item is tried again. A parked one that Kora
//!   takes unparks its shape. A hold ends when none of its items is left in
//!   the spool (the cap dropped them);
//! * an item that gets no answer while other pushes do is parked. After
//!   [`SILENT_LIMIT`] in a row with no item answered, it is the path for
//!   items that fails, not the items: no more are split or parked, and now
//!   and then the newest item is tried on its own, to see (FT-1911). One
//!   sent so without an answer stays out of the batches (Kora may have taken
//!   it), is tried once more under its id, and then another has the turn;
//! * after a refusal, heartbeats travel on their own, with their own
//!   backoff, so they keep flowing whenever Kora takes them;
//! * heartbeats taken for a batch go back in the queue if the batch cannot
//!   be sealed or Kora answers 413 or 400 with items; a batch of heartbeats
//!   alone that Kora refuses with a 400 is discarded (the next heartbeat replaces them);
//! * orders only ever reach `tentacle-act` through [`gate`], and at most
//!   [`MAX_ACT_IN_FLIGHT`] run at once ([`ActSlots`]); the rest are refused
//!   with a self-event. Kora's reply carries none yet.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kora_core::wire::Mode;
use kora_core::{Event, Heartbeat, Order, Severity, Source, WouldHave};
use serde::Deserialize;

use crate::config::Act;
use crate::keys::DeviceKey;
use crate::spool::{Item, Kind, Shape, Spool};
use crate::util::hex;

pub use kora_core::batch::{
    BATCH_DOMAIN, BATCH_PATH, BATCH_V, Batch, MAX_BODY, MAX_EVENTS, MAX_HEARTBEATS, MAX_WOULD_HAVES,
};

/// Longest wait after a 403 (device not enrolled yet). The wait is the
/// normal backoff capped here, so a key Flynn has just accepted starts
/// sending within a minute (FT-839).
pub const REFUSED_MAX_WAIT_MS: i64 = 60_000;
/// How long to wait after a 429 without `Retry-After`.
pub const TOO_MANY_WAIT_MS: i64 = 60_000;
/// Longest wait between tries while Kora cannot be reached: she is used
/// again within this much of being back, well inside the three heartbeats
/// she waits before calling a device silent.
pub const AWAY_MAX_WAIT_MS: i64 = 30_000;
/// How long Kora cannot be reached before the log says so. A restart of
/// ARCADE's service takes well under a minute (its unit allows 30 s to
/// stop); Kora's own silence check is what catches a device that stays away.
pub const AWAY_QUIET_MS: i64 = 120_000;
/// And not before this many tries, so that one try before a laptop slept and
/// one after it woke are not a long outage.
const AWAY_MIN_TRIES: u64 = 3;
/// A try this long (and what `Retry-After` asked) after a failed one starts
/// the count again: the device slept, or had nothing to send.
pub const AWAY_GAP_MS: i64 = 180_000;
/// The log also speaks when tries have failed for this much of the last
/// [`AWAY_WINDOW_MS`], though some between them worked. A restart is well
/// under a minute, so one in ten minutes stays quiet.
pub const AWAY_FLAP_MS: i64 = 180_000;
/// The time [`AWAY_FLAP_MS`] is counted over.
pub const AWAY_WINDOW_MS: i64 = 10 * 60_000;
/// How the transport's words for a failed TLS begin: no outage.
const TLS_WHY: &str = "TLS error";
/// Most items of one shape parked with none of that shape delivered in
/// between, before the shape is held. A few bad events in a row happen;
/// more than this looks like a Kora and a Tentacle that do not agree on the
/// shape, where every one would be refused.
pub const PARK_LIMIT: u32 = 5;
/// Most items parked for getting no answer with no item answered in between:
/// past this the items are not what is wrong.
pub const SILENT_LIMIT: u32 = 3;
/// How long before looking again for an item of a held shape that has none.
const PROBE_IDLE_MS: i64 = 5_000;
/// Most items of a shape remembered as tried.
const MAX_TRIED: usize = 1024;

/// Kora's reply (fields it does not know yet are ignored).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Reply {
    /// Signed orders (only run through the gate). Kora sends none yet.
    #[serde(default)]
    pub orders: Vec<Order>,
    /// The batch was already taken.
    #[serde(default)]
    pub duplicate: bool,
    /// Kora's state word on a 403 (`waiting`, `refused`...).
    #[serde(default)]
    pub state: Option<String>,
    /// Kora's error word on a 4xx.
    #[serde(default)]
    pub error: Option<String>,
    /// Kora's message on a 400.
    #[serde(default)]
    pub message: Option<String>,
}

/// Serialise and sign a batch: (body, signature hex).
pub fn seal(b: &Batch, key: &DeviceKey) -> Result<(Vec<u8>, String), String> {
    let body = serde_json::to_vec(b).map_err(|_| "cannot encode the batch".to_string())?;
    let mut msg = BATCH_DOMAIN.to_vec();
    msg.extend_from_slice(&body);
    Ok((body, hex(&key.sign(&msg))))
}

/// Check a sealed batch (what Kora does; used by the tests).
pub fn verify_sealed(body: &[u8], sig_hex: &str, public: &[u8; 32]) -> bool {
    let Some(sig) = crate::util::unhex(sig_hex) else {
        return false;
    };
    let mut msg = BATCH_DOMAIN.to_vec();
    msg.extend_from_slice(body);
    crate::keys::verify(public, &msg, &sig)
}

/// An HTTP answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Response {
    /// The status.
    pub status: u16,
    /// The body (at most 1 MiB).
    pub body: Vec<u8>,
    /// `Retry-After`, in seconds, when given as a number.
    pub retry_after_s: Option<u64>,
}

/// The HTTP side, behind a trait for tests.
pub trait Transport: Send {
    /// POST `body` to `path`. Err carries no secret.
    fn post(
        &self,
        path: &str,
        body: &[u8],
        headers: &[(&'static str, String)],
    ) -> Result<Response, String>;
}

/// HTTPS to Kora.
pub struct Https {
    base: String,
    agent: ureq::Agent,
}

impl Https {
    // rustls marks the ring provider deprecated only because it has no
    // post-quantum key exchange; ring is the provider this workspace chose
    // (no aws-lc, no cmake), as in eero-reader.
    #[allow(deprecated)]
    /// A client for `base` (checked by the config: https, or http to
    /// loopback), trusting `ca_pem` instead of the built-in roots if given.
    pub fn new(base: &str, timeout: Duration, ca_pem: Option<&[u8]>) -> Result<Https, String> {
        let mut tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(Arc::new(rustls::crypto::ring::default_provider()));
        if let Some(pem) = ca_pem {
            let certs: Vec<ureq::tls::Certificate<'static>> = ureq::tls::parse_pem(pem)
                .filter_map(|i| match i {
                    Ok(ureq::tls::PemItem::Certificate(c)) => Some(c),
                    _ => None,
                })
                .collect();
            if certs.is_empty() {
                return Err("kora.ca_file holds no certificate".into());
            }
            tls = tls.root_certs(ureq::tls::RootCerts::new_with_certs(&certs));
        }
        let plain = base.starts_with("http://");
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .max_redirects(0)
            .https_only(!plain)
            .tls_config(tls.build())
            .user_agent(concat!("tentacle/", env!("CARGO_PKG_VERSION")))
            .build()
            .into();
        Ok(Https {
            base: base.trim_end_matches('/').to_string(),
            agent,
        })
    }
}

fn why(e: &ureq::Error) -> String {
    use ureq::Error as E;
    match e {
        E::Timeout(_) => "timed out".into(),
        E::HostNotFound => "host not found".into(),
        E::ConnectionFailed => "connection failed".into(),
        E::Io(e) => io_why(e),
        E::Tls(_) => TLS_WHY.into(),
        E::Rustls(e) => tls_why(e),
        E::BodyExceedsLimit(_) => "reply too large".into(),
        _ => "request failed".into(),
    }
}

/// A failed handshake reaches ureq as an I/O error that wraps rustls's own
/// (`complete_io`), so the certificate is looked for there.
fn io_why(e: &std::io::Error) -> String {
    match e.get_ref().and_then(|i| i.downcast_ref::<rustls::Error>()) {
        Some(tls) => tls_why(tls),
        None if e.kind() == std::io::ErrorKind::InvalidData => TLS_WHY.into(),
        None => format!("network error ({:?})", e.kind()),
    }
}

/// In fixed words: rustls's own would name the hosts in the certificate.
fn tls_why(e: &rustls::Error) -> String {
    use rustls::CertificateError as C;
    let what = match e {
        rustls::Error::InvalidCertificate(c) => match c {
            C::NotValidForName | C::NotValidForNameContext { .. } => {
                "the certificate is for another name"
            }
            C::Expired | C::ExpiredContext { .. } => "the certificate has expired",
            C::NotValidYet | C::NotValidYetContext { .. } => {
                "the certificate is not valid yet (check this device's clock)"
            }
            C::UnknownIssuer => "the certificate's issuer is not trusted",
            _ => "the certificate is not trusted",
        },
        rustls::Error::InvalidMessage(_) => "the answer is not TLS",
        _ => return TLS_WHY.into(),
    };
    format!("{TLS_WHY}: {what}")
}

impl Transport for Https {
    fn post(
        &self,
        path: &str,
        body: &[u8],
        headers: &[(&'static str, String)],
    ) -> Result<Response, String> {
        let url = format!("{}{}", self.base, path);
        let mut r = self
            .agent
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json");
        for (k, v) in headers {
            r = r.header(*k, v.as_str());
        }
        let mut resp = r.send(body).map_err(|e| why(&e))?;
        let status = resp.status().as_u16();
        let retry_after_s = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        let body = resp
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_vec()
            .unwrap_or_default();
        Ok(Response {
            status,
            body,
            retry_after_s,
        })
    }
}

/// Exponential backoff with jitter.
#[derive(Debug, Clone)]
pub struct Backoff {
    min_ms: i64,
    max_ms: i64,
    cur_ms: i64,
    /// Not before this time, unix ms.
    pub until_ms: i64,
    /// When that wait was set: a clock stepped back past it ends the wait.
    since_ms: i64,
}

impl Backoff {
    /// From 2 s up to `max`.
    pub fn new(max: Duration) -> Backoff {
        let max_ms = i64::try_from(max.as_millis()).unwrap_or(300_000).max(2000);
        Backoff {
            min_ms: 2000,
            max_ms,
            cur_ms: 0,
            until_ms: 0,
            since_ms: 0,
        }
    }

    /// A failure at `now_ms`: wait longer next time.
    pub fn fail(&mut self, now_ms: i64) {
        self.cur_ms = if self.cur_ms == 0 {
            self.min_ms
        } else {
            (self.cur_ms * 2).min(self.max_ms)
        };
        // Up to a quarter of jitter, so devices do not retry in step.
        let jitter = (now_ms.rem_euclid(1000) * self.cur_ms / 4000).max(0);
        self.wait_until(now_ms, now_ms + self.cur_ms + jitter);
    }

    /// Wait from `now_ms` until `until_ms`.
    fn wait_until(&mut self, now_ms: i64, until_ms: i64) {
        self.since_ms = now_ms;
        self.until_ms = until_ms;
    }

    /// A failure whose wait is never longer than `cap_ms` (jitter included).
    pub fn fail_capped(&mut self, now_ms: i64, cap_ms: i64) {
        self.fail(now_ms);
        self.cur_ms = self.cur_ms.min(cap_ms);
        self.until_ms = self.until_ms.min(now_ms + cap_ms);
    }

    /// A try that found Kora away (FT-1376): at most [`AWAY_MAX_WAIT_MS`],
    /// less up to a quarter chosen at random, so that devices waiting for
    /// the same restart do not arrive together. Her `Retry-After` (or her
    /// proxy's) is waited out instead, and up to a quarter more.
    pub fn fail_away(&mut self, now_ms: i64, retry_after_s: Option<u64>) {
        self.fail_capped(now_ms, AWAY_MAX_WAIT_MS);
        let until = match retry_after_s {
            Some(s) => {
                // `Retry-After: 0` must not mean again at once
                let wait = (i64::try_from(s.min(3600)).unwrap_or(3600) * 1000).max(self.min_ms);
                now_ms + wait + spread(wait / 4)
            }
            None => self.until_ms - spread((self.until_ms - now_ms) / 4),
        };
        self.wait_until(now_ms, until);
    }

    /// The wait after a failed try.
    fn after(&mut self, now_ms: i64, away: Option<Option<u64>>) {
        match away {
            Some(retry_after_s) => self.fail_away(now_ms, retry_after_s),
            None => self.fail(now_ms),
        }
    }

    /// A success: back to normal.
    pub fn ok(&mut self) {
        self.cur_ms = 0;
        self.until_ms = 0;
    }

    /// May it try now? A wall clock set back to before the wait began would
    /// otherwise stretch it by the size of the step (FT-1570).
    pub fn ready(&self, now_ms: i64) -> bool {
        now_ms >= self.until_ms || now_ms < self.since_ms
    }
}

/// A random number from 0 to `span`: a new hasher is keyed at random.
fn spread(span: i64) -> i64 {
    let n = RandomState::new().hash_one(0u8);
    let range = u64::try_from(span).unwrap_or(0).saturating_add(1);
    i64::try_from(n % range).unwrap_or(0)
}

/// A failing push is written to the Tentacle's own log (stderr, so the
/// journal) at most this often while the reason stays the same.
pub const PUSH_LOG_REPEAT_MS: i64 = 10 * 60_000;
/// And at most this often when the reason changes.
pub const PUSH_LOG_MIN_GAP_MS: i64 = 60_000;

/// Which push outcomes go to the Tentacle's own log (FT-839): the first
/// refusal with its reason, a changed reason or a reminder while it keeps
/// being refused (rate limited), and the first success after a line. A Kora
/// that is only away gets no line until it has lasted, or comes back too
/// often, and then one at most every [`PUSH_LOG_REPEAT_MS`] (FT-1376). Items
/// tried on their own have a log of their own, so that one which gets through
/// does not hide a batch that never does.
#[derive(Debug, Clone, Default)]
pub struct PushLog {
    failing_since_ms: Option<i64>,
    failures: u64,
    last_line_ms: i64,
    last_why: String,
    /// A line has been written since the last delivery.
    said: bool,
    /// That line was about an outage.
    said_away: bool,
    /// When the outage that is going on began, and its tries.
    away_since_ms: Option<i64>,
    away_tries: u64,
    /// The last try, if it found Kora away: when, and the wait asked for.
    away_last: Option<(i64, i64)>,
    /// The time between such a try and the next one, of late: (from, to).
    down: VecDeque<(i64, i64)>,
    /// When the last line about an outage was written.
    away_line_ms: Option<i64>,
}

impl PushLog {
    /// Account the time since a try that found Kora away.
    fn tried(&mut self, now_ms: i64) {
        if let Some((then, asked)) = self.away_last.take() {
            // the wait is what was asked and up to a quarter more
            let most = asked.saturating_add(asked / 4).saturating_add(AWAY_GAP_MS);
            if (0..=most).contains(&now_ms.saturating_sub(then)) {
                self.down.push_back((then, now_ms));
            } else {
                // asleep, or a clock that jumped: nothing is known of it
                self.away_since_ms = None;
                self.away_tries = 0;
                self.failing_since_ms = None;
                self.failures = 0;
            }
        }
        // nor anything from before a clock was set back: it would end after
        // now, stay counted, and take time away from what comes after it
        let from = now_ms.saturating_sub(AWAY_WINDOW_MS);
        self.down.retain(|d| d.1 > from && d.1 <= now_ms);
    }

    /// Kora answered, so no outage is going on.
    fn not_away(&mut self) {
        self.away_since_ms = None;
        self.away_tries = 0;
    }

    /// A try at `now_ms` that found Kora away; `asked_ms` is what
    /// `Retry-After` asked for, or 0. A line once this has lasted
    /// [`AWAY_QUIET_MS`], or has taken [`AWAY_FLAP_MS`] of the last ten
    /// minutes.
    pub fn failed_away(&mut self, now_ms: i64, why: &str, asked_ms: i64) -> Option<String> {
        self.tried(now_ms);
        self.failures += 1;
        self.failing_since_ms.get_or_insert(now_ms);
        let lasted = now_ms - *self.away_since_ms.get_or_insert(now_ms);
        self.away_tries += 1;
        self.away_last = Some((now_ms, asked_ms));
        let from = now_ms.saturating_sub(AWAY_WINDOW_MS);
        let down: i64 = self.down.iter().map(|d| d.1 - d.0.max(from)).sum();
        let long = lasted >= AWAY_QUIET_MS && self.away_tries >= AWAY_MIN_TRIES;
        let often = down >= AWAY_FLAP_MS;
        let lately = self
            .away_line_ms
            .is_some_and(|t| (0..PUSH_LOG_REPEAT_MS).contains(&now_ms.saturating_sub(t)));
        if !(long || often) || lately {
            return None;
        }
        self.away_line_ms = Some(now_ms);
        if !long {
            return Some(format!(
                "push to Kora keeps failing ({}s of the last {}s, though some tries work): {why}",
                down / 1000,
                AWAY_WINDOW_MS / 1000
            ));
        }
        let still = if self.said && self.said_away {
            "still failing"
        } else {
            "failed"
        };
        self.said = true;
        self.said_away = true;
        self.last_line_ms = now_ms;
        self.last_why = why.to_string();
        Some(format!(
            "push to Kora {still} for {}s ({} tries): {why}",
            lasted / 1000,
            self.away_tries
        ))
    }

    /// An answer at `now_ms` that delivered no items (heartbeats sent on
    /// their own): ends an outage, not a refusal.
    pub fn reached(&mut self, now_ms: i64) -> Option<String> {
        if !self.said || self.said_away {
            return self.delivered(now_ms);
        }
        self.tried(now_ms);
        self.not_away();
        None
    }

    /// She answered at `now_ms` and still refuses: any outage is over, and
    /// nothing works again yet.
    pub fn still_refused(&mut self, now_ms: i64) {
        self.tried(now_ms);
        self.not_away();
        if !self.said {
            self.failing_since_ms = None;
            self.failures = 0;
        }
    }

    /// Whether there is a failure that a success would end.
    pub fn is_failing(&self) -> bool {
        self.said || self.failing_since_ms.is_some()
    }

    /// A failed try at `now_ms`: the line to log, if one is due.
    pub fn failed(&mut self, now_ms: i64, why: &str) -> Option<String> {
        self.tried(now_ms);
        self.not_away();
        self.failures += 1;
        let since = *self.failing_since_ms.get_or_insert(now_ms);
        if !self.said {
            self.said = true;
            self.last_line_ms = now_ms;
            self.last_why = why.to_string();
            return Some(format!("push to Kora failed: {why}"));
        };
        // A clock set back: a line is due, not one wait as long as the step.
        let gap = match now_ms.saturating_sub(self.last_line_ms) {
            g if g < 0 => i64::MAX,
            g => g,
        };
        let changed = why != self.last_why;
        // a refusal after an outage line is news at once
        let soon = self.said_away || gap >= PUSH_LOG_MIN_GAP_MS;
        if (changed && soon) || gap >= PUSH_LOG_REPEAT_MS {
            self.said_away = false;
            self.last_line_ms = now_ms;
            self.last_why = why.to_string();
            return Some(format!(
                "push to Kora still failing ({} tries over {}s): {why}",
                self.failures,
                now_ms.saturating_sub(since).max(0) / 1000
            ));
        }
        None
    }

    /// A delivered batch at `now_ms`: a line when it follows one.
    pub fn delivered(&mut self, now_ms: i64) -> Option<String> {
        self.tried(now_ms);
        self.not_away();
        let since = match self.failing_since_ms.take() {
            Some(since) => since,
            None if self.said => now_ms,
            None => return None,
        };
        let said = std::mem::take(&mut self.said);
        self.said_away = false;
        let line = if self.failures == 0 {
            "push to Kora works again".to_string()
        } else {
            format!(
                "push to Kora works again after {} failed tries over {}s",
                self.failures,
                now_ms.saturating_sub(since).max(0) / 1000
            )
        };
        self.failures = 0;
        self.last_why.clear();
        said.then_some(line)
    }
}

/// What the gate decided about an order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    /// Hand it to `tentacle-act`.
    Run,
    /// Do not; why.
    Ignore(String),
}

/// The gate in front of `tentacle-act`: the config must say
/// `act = "enabled"` **and** the order's playbook must be `enforce` on
/// this device. Both are off in this round, so every order is ignored
/// (and recorded). `tentacle-act` checks the signature, device, expiry,
/// nonce and allowlist again on its own.
pub fn gate(order: &Order, act: Act, modes: &BTreeMap<String, Mode>) -> Gate {
    if act != Act::Enabled {
        return Gate::Ignore("act is disabled in the config".into());
    }
    match modes.get(&order.playbook) {
        Some(Mode::Enforce) => Gate::Run,
        Some(m) => Gate::Ignore(format!("playbook is in {m:?} mode here, not enforce")),
        None => Gate::Ignore("playbook is not known here".into()),
    }
}

/// The longest `tentacle-act` can take for one order: it refuses an order
/// whose worst case is over 20 minutes, and its unit stops it after 25
/// (`TimeoutStartSec`); one more minute for the socket.
pub const ACT_TIMEOUT: Duration = Duration::from_secs(26 * 60);

/// Most orders handed to `tentacle-act` at once (its socket takes two
/// connections, `MaxConnections=2`).
pub const MAX_ACT_IN_FLIGHT: usize = 2;

/// A count of the `tentacle-act` runs in flight, so a reply full of orders
/// cannot start a thread for each one. Cloning shares the count.
#[derive(Debug, Clone)]
pub struct ActSlots {
    max: usize,
    used: Arc<Mutex<usize>>,
}

/// One taken slot; dropping it frees the slot.
#[derive(Debug)]
pub struct ActSlot {
    used: Arc<Mutex<usize>>,
}

impl ActSlots {
    /// At most `max` (at least 1) at once.
    pub fn new(max: usize) -> ActSlots {
        ActSlots {
            max: max.max(1),
            used: Arc::new(Mutex::new(0)),
        }
    }

    /// Take a slot, or `None` when all are busy (the order is refused, not
    /// queued: a queued order could outlive its expiry).
    pub fn try_take(&self) -> Option<ActSlot> {
        let mut n = self.used.lock().ok()?;
        if *n >= self.max {
            return None;
        }
        *n += 1;
        Some(ActSlot {
            used: Arc::clone(&self.used),
        })
    }

    /// Slots in use.
    pub fn in_use(&self) -> usize {
        self.used.lock().map(|n| *n).unwrap_or(self.max)
    }
}

impl Drop for ActSlot {
    fn drop(&mut self) {
        if let Ok(mut n) = self.used.lock() {
            *n = n.saturating_sub(1);
        }
    }
}

/// Hand the order to `tentacle-act` over its socket (socket activation
/// starts one root process per connection, stdin and stdout on the
/// socket); its JSON result.
pub fn run_act(socket: &str, order: &Order, timeout: Duration) -> serde_json::Value {
    let fail = |why: &str| serde_json::json!({"v": 1, "order": order.id, "ok": false, "refused": why, "dry_run": false, "steps": []});
    let Ok(input) = serde_json::to_vec(order) else {
        return fail("cannot encode the order");
    };
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let mut s = match UnixStream::connect(socket) {
            Ok(s) => s,
            Err(e) => return fail(&format!("cannot reach tentacle-act: {}", e.kind())),
        };
        let _ = s.set_write_timeout(Some(Duration::from_secs(10)));
        if s.write_all(&input).is_err() || s.shutdown(std::net::Shutdown::Write).is_err() {
            return fail("cannot send the order to tentacle-act");
        }
        let _ = s.set_read_timeout(Some(timeout));
        let mut b = Vec::new();
        if let Err(e) = (&mut s).take(256 * 1024).read_to_end(&mut b) {
            return fail(&format!("no answer from tentacle-act: {}", e.kind()));
        }
        serde_json::from_slice(&b).unwrap_or_else(|_| fail("tentacle-act gave no JSON"))
    }
    #[cfg(not(unix))]
    {
        let _ = (socket, input, timeout);
        fail("tentacle-act needs a Unix system")
    }
}

/// The log line for an item of the shape `name` that is parked for getting
/// no answer.
fn silent_note(name: &str) -> String {
    format!(
        "a {name} item got no answer {MAX_UNANSWERED} times while other pushes got through: parked, and tried on its own"
    )
}

/// One sealed batch, sent until Kora answers for it.
#[derive(Debug, Clone)]
struct Sealed {
    seqs: Vec<u64>,
    /// Not yet signed: `sent_ms` is stamped at every send.
    batch: Batch,
}

/// How the held and parked items of a shape are tried again.
#[derive(Debug, Clone)]
struct Probe {
    wait: Backoff,
    tried: BTreeSet<u64>,
    /// Where the walk through the older items has got to.
    cursor: u64,
    older_next: bool,
    /// The item whose try found Kora away: she may have taken it. It is
    /// tried again, under its id, before any other of its shape, so that no
    /// other gets through first and sends it into a batch under a new one.
    /// At most [`MAX_UNANSWERED`] times.
    unanswered: Option<Unanswered>,
}

/// The tries of one item that got no answer of hers.
#[derive(Debug, Clone, Copy)]
struct Unanswered {
    seq: u64,
    /// How many counted: the first, and each with another push taken since
    /// the one before (an outage counts once).
    times: u32,
    /// [`Pusher::taken`] at the last one that counted.
    taken: u64,
}

/// The unanswered sends of one batch.
#[derive(Debug, Clone)]
struct Lost {
    seqs: Vec<u64>,
    /// As [`Unanswered::times`].
    times: u32,
    taken: u64,
}

/// After this many unanswered tries of one item, while other pushes get
/// through, it is parked and the next item has its turn.
const MAX_UNANSWERED: u32 = 3;
/// Most items kept out of the batches for having been sent on their own
/// without an answer.
const MAX_ALONE: usize = 8;

/// An item sent on its own to see whether items get through, with no answer.
#[derive(Debug, Clone, Copy, Default)]
struct Alone {
    sends: u32,
    /// [`Pusher::looks`] at its last send.
    tried: u64,
    /// As [`Unanswered::times`] and [`Unanswered::taken`], counted once the
    /// path works.
    times: u32,
    taken: u64,
}

/// Whether this answer says that the path for items works.
fn answers_items(status: u16) -> bool {
    matches!(status, 200..=299 | 400 | 413)
}

/// Count one more item parked for silence, with the line or lines it is
/// worth.
fn count_silent(run: &mut u32, notes: &mut Vec<String>, name: &str) {
    notes.push(silent_note(name));
    *run = run.saturating_add(1);
    if *run == SILENT_LIMIT {
        notes.push(format!(
            "{SILENT_LIMIT} items in a row got no answer while other pushes got through: \
             it is Kora's path for items that fails, not the items. No more are split or \
             parked until she answers one"
        ));
    }
}

impl Probe {
    fn new(max: Duration, now: i64) -> Probe {
        let mut wait = Backoff::new(max);
        wait.fail(now);
        Probe {
            wait,
            tried: BTreeSet::new(),
            cursor: 0,
            older_next: false,
            unanswered: None,
        }
    }

    /// The item to try, of those held (oldest first): in turn the newest
    /// not tried yet (critical first) and the next of a walk from the
    /// oldest, so that neither a new item nor an old one waits for ever.
    fn pick(&mut self, held: &[&Item]) -> Option<u64> {
        let oldest = held.first()?.seq;
        if let Some(seq) = self.unanswered.map(|u| u.seq)
            && held.iter().any(|i| i.seq == seq)
        {
            return Some(seq);
        }
        let newest = held
            .iter()
            .filter(|i| !self.tried.contains(&i.seq))
            .max_by_key(|i| (i.sev == Severity::Critical, i.seq))
            .map(|i| i.seq);
        let seq = match newest {
            Some(seq) if !self.older_next => seq,
            _ => {
                let next = held.iter().find(|i| i.seq > self.cursor);
                self.cursor = next.map_or(oldest, |i| i.seq);
                self.cursor
            }
        };
        self.older_next = !self.older_next;
        self.tried.insert(seq);
        if self.tried.len() > MAX_TRIED {
            self.tried.pop_first();
        }
        Some(seq)
    }
}

/// Whether any item is left that is tried on its own: parked, or held.
pub fn has_probe_items(spool: &Spool) -> bool {
    if spool.parked().next().is_some() {
        return true;
    }
    let held = spool.held_shapes();
    !held.is_empty()
        && spool
            .peek(usize::MAX)
            .iter()
            .any(|i| held.iter().any(|h| h == spool.shape_of(i)))
}

/// What one [`Pusher::step`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Nothing to send.
    Idle,
    /// Backing off.
    Waiting,
    /// Kora took it (or had it already).
    Delivered {
        /// Spool items delivered.
        items: usize,
        /// Orders in the reply (only for the gate).
        orders: Vec<Order>,
    },
    /// Not delivered; tried again later. Why.
    Retry(String),
    /// Kora answered 413 for one item alone: it was dropped.
    Dropped(String),
    /// Kora refused one item alone: it was parked.
    Parked(String),
    /// Kora still refuses an item tried again: she answered, so this is no
    /// failure of the push.
    ProbeRefused(String),
    /// Kora does not take this device yet (403): the spool is kept.
    Refused(String),
    /// Heartbeats sent on their own were taken, while items are not.
    Heartbeat {
        /// Orders in the reply (only for the gate).
        orders: Vec<Order>,
    },
}

/// The sending side: seals batches from the spool and sends them.
pub struct Pusher {
    transport: Box<dyn Transport>,
    key: DeviceKey,
    device: String,
    batch_max: usize,
    cur_max: usize,
    /// Backoff.
    pub backoff: Backoff,
    pending: Option<Sealed>,
    refused_reported: bool,
    clock_reported: bool,
    heartbeats_reported: bool,
    /// Shapes whose hold has been reported.
    holds_reported: BTreeSet<String>,
    /// Kora has refused a batch and no item has been taken since:
    /// heartbeats travel on their own.
    trouble: bool,
    /// The shapes with held or parked items being tried.
    probes: BTreeMap<String, Probe>,
    max_backoff: Duration,
    /// The wait of the heartbeats that travel on their own.
    hb_backoff: Backoff,
    /// Kora's 429: nothing at all is sent before this.
    slow: Backoff,
    /// The last post found Kora away: its `Retry-After`, if it had one.
    away: Option<Option<u64>>,
    /// The last step's post was one item tried on its own.
    probed: bool,
    /// Posts Kora took.
    taken: u64,
    /// Items parked because no try of theirs got an answer: another item of
    /// their shape getting through does not put them back into a batch.
    silent: BTreeSet<u64>,
    /// The batch that got no answer, and how often.
    lost: Option<Lost>,
    /// Items parked for silence since an item was last answered.
    silent_run: u32,
    /// Past [`SILENT_LIMIT`]: try the newest item on its own.
    look: bool,
    /// Items tried so without an answer, by their number: out of the batches
    /// until she answers for them. Not kept over a restart.
    alone: BTreeMap<u64, Alone>,
    /// Takes turns between those and the batches.
    alone_turn: bool,
    looks: u64,
    /// Lines for the local log ([`Pusher::take_notes`]).
    notes: Vec<String>,
    /// Heartbeats waiting to go (the newest [`MAX_HEARTBEATS`]).
    pub heartbeats: Arc<Mutex<Vec<Heartbeat>>>,
}

/// Only the newest state report of the queue is kept (FT-1374): an older one
/// says what was, is judged by nobody, and sixteen would not fit a batch.
fn keep_newest_state(queue: &mut [Heartbeat]) {
    let newest = queue.iter().rposition(|h| h.state.is_some());
    for (i, h) in queue.iter_mut().enumerate() {
        if Some(i) != newest {
            h.state = None;
        }
    }
}

/// The self-event of an item tried on its own that could not be taken out of
/// the spool.
fn spool_failed(device: &str, why: &str) -> Event {
    push_event(device, Severity::Error, format!("spool: {why}"))
}

/// A self-event from the sending side.
pub fn push_event(device: &str, sev: Severity, msg: String) -> Event {
    Event::new(device, Source::App, crate::util::now_ms(), sev, msg)
        .with_field("component", "tentacle")
}

impl Pusher {
    /// A pusher.
    pub fn new(
        transport: Box<dyn Transport>,
        key: DeviceKey,
        device: &str,
        batch_max: usize,
        max_backoff: Duration,
    ) -> Pusher {
        let batch_max = batch_max.clamp(1, MAX_EVENTS + MAX_WOULD_HAVES);
        Pusher {
            transport,
            key,
            device: device.to_string(),
            batch_max,
            cur_max: batch_max,
            backoff: Backoff::new(max_backoff),
            pending: None,
            refused_reported: false,
            clock_reported: false,
            heartbeats_reported: false,
            holds_reported: BTreeSet::new(),
            trouble: false,
            probes: BTreeMap::new(),
            max_backoff,
            hb_backoff: Backoff::new(Duration::from_millis(REFUSED_MAX_WAIT_MS.unsigned_abs())),
            slow: Backoff::new(max_backoff),
            away: None,
            probed: false,
            taken: 0,
            silent: BTreeSet::new(),
            lost: None,
            silent_run: 0,
            look: false,
            alone: BTreeMap::new(),
            alone_turn: false,
            looks: 0,
            notes: Vec::new(),
            heartbeats: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Whether the last step's post found Kora away (not reached, 502 or
    /// 504, or a 503 that is her restart or her proxy's).
    pub fn away(&self) -> bool {
        self.away.is_some()
    }

    /// What that answer's `Retry-After` asked for, or 0.
    pub fn asked_ms(&self) -> i64 {
        let s = self.away.flatten().unwrap_or(0).min(3600);
        i64::try_from(s).unwrap_or(3600) * 1000
    }

    /// Whether the last step's post was one held or parked item on its own.
    pub fn probed(&self) -> bool {
        self.probed
    }

    /// What was parked for getting no answers, to log: each item once, and
    /// nothing of what it holds.
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// The batch `p` got no answer of hers. An outage only repeats it. When
    /// other pushes get through (heartbeats go on their own meanwhile, to
    /// see), something in it is what she never answers: after
    /// [`MAX_UNANSWERED`] such sends it is halved, down to the one item,
    /// which is parked. None: send it again as it is, which is also all that
    /// is done once [`SILENT_LIMIT`] items in a row were parked so.
    fn batch_unanswered(&mut self, spool: &Mutex<Spool>, p: &Sealed, now: i64) -> Option<Step> {
        self.trouble = true;
        let times = match self.lost.as_ref().filter(|l| l.seqs == p.seqs) {
            Some(l) if l.taken == self.taken => l.times,
            Some(l) => l.times + 1,
            None => 1,
        };
        if times < MAX_UNANSWERED {
            self.lost = Some(Lost {
                seqs: p.seqs.clone(),
                times,
                taken: self.taken,
            });
            return None;
        }
        if self.silent_run >= SILENT_LIMIT {
            self.lost = None;
            self.look = true;
            return None;
        }
        let mut sp = spool.lock().ok()?;
        // Seal again, under a new id.
        self.lost = None;
        self.pending = None;
        sp.clear_batch();
        self.requeue_heartbeats(p.batch.heartbeats.clone());
        self.backoff.ok();
        // her `Retry-After` is waited out, split or not
        match self.away {
            Some(Some(s)) => self.backoff.fail_away(now, Some(s)),
            _ => self.backoff.fail(now),
        }
        if p.seqs.len() > 1 {
            self.cur_max = p.seqs.len() / 2;
            return Some(Step::Retry(
                "a batch gets no answer; halving to find the item".into(),
            ));
        }
        self.cur_max = self.batch_max;
        let seq = *p.seqs.first()?;
        let name = sp.shape_of(sp.get(seq)?).to_string();
        sp.set_parked(&[seq], true);
        drop(sp);
        if self.silent.insert(seq) {
            count_silent(&mut self.silent_run, &mut self.notes, &name);
        }
        Some(Step::Retry(format!("a {name} item gets no answer")))
    }

    /// Forget the batch being sent, after a panic in a step; the spool
    /// still has its items and its id.
    pub fn reset(&mut self) {
        self.pending = None;
    }

    /// Queue a heartbeat (keeping the newest [`MAX_HEARTBEATS`]).
    pub fn heartbeat(&self, hb: Heartbeat) {
        if let Ok(mut v) = self.heartbeats.lock() {
            v.push(hb);
            let extra = v.len().saturating_sub(MAX_HEARTBEATS);
            v.drain(..extra);
            keep_newest_state(&mut v);
        }
    }

    /// Put heartbeats that were not sent back in front of the queue (they
    /// are older than any queued since), keeping the newest
    /// [`MAX_HEARTBEATS`].
    fn requeue_heartbeats(&self, mut old: Vec<Heartbeat>) {
        if old.is_empty() {
            return;
        }
        if let Ok(mut v) = self.heartbeats.lock() {
            old.append(&mut v);
            let extra = old.len().saturating_sub(MAX_HEARTBEATS);
            old.drain(..extra);
            keep_newest_state(&mut old);
            *v = old;
        }
    }

    /// Seal the next batch, if there is anything to send. Heartbeats taken
    /// for it go back in the queue when sealing fails.
    fn seal_next(&mut self, spool: &mut Spool, now: i64) -> Result<Option<Sealed>, String> {
        // Resume the recorded batch (after a restart) under its own id,
        // without adding anything new to it.
        let resumed = spool.batch();
        let hbs: Vec<Heartbeat> = if resumed.is_some() || self.trouble {
            Vec::new()
        } else {
            self.take_heartbeats()
        };
        let (id, seqs) = match resumed {
            Some((id, mut seqs)) => {
                seqs.retain(|s| {
                    !self.alone.contains_key(s)
                        && spool.get(*s).is_some_and(|i| spool.open_to_send(i))
                });
                (Some(id), seqs)
            }
            None => (
                None,
                spool
                    .peek_open(self.cur_max + self.alone.len())
                    .iter()
                    .map(|i| i.seq)
                    .filter(|s| !self.alone.contains_key(s))
                    .take(self.cur_max)
                    .collect(),
            ),
        };
        let res = self.seal_with(spool, now, id, seqs, hbs.clone());
        if res.is_err() {
            self.requeue_heartbeats(hbs);
        }
        res
    }

    fn take_heartbeats(&self) -> Vec<Heartbeat> {
        self.heartbeats
            .lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    }

    /// A batch with these heartbeats and no items yet.
    fn batch_of(&self, batch_id: String, now: i64, heartbeats: Vec<Heartbeat>) -> Batch {
        Batch {
            v: BATCH_V,
            device: self.device.clone(),
            batch_id,
            sent_ms: now,
            events: Vec::new(),
            heartbeats,
            would_haves: Vec::new(),
        }
    }

    fn seal_with(
        &mut self,
        spool: &mut Spool,
        now: i64,
        id: Option<String>,
        seqs: Vec<u64>,
        hbs: Vec<Heartbeat>,
    ) -> Result<Option<Sealed>, String> {
        let mut b = self.batch_of(String::new(), now, hbs);
        let mut used = Vec::new();
        let mut junk = Vec::new();
        for seq in seqs {
            let Some(it) = spool.get(seq) else { continue };
            match add_item(&mut b, it) {
                Added::Yes => used.push(seq),
                Added::Junk => junk.push(seq),
                Added::Full => {}
            }
        }
        if !junk.is_empty() {
            spool.ack(&junk)?;
        }
        if used.is_empty() && b.heartbeats.is_empty() {
            spool.clear_batch();
            return Ok(None);
        }
        b.batch_id = id.unwrap_or_else(|| {
            format!(
                "b-{now}-{}-{}",
                used.first().copied().unwrap_or(0),
                used.len()
            )
        });
        let (mut body, _) = seal(&b, &self.key)?;
        // Too big for Kora: send the first half (the rest goes next time).
        while body.len() > MAX_BODY && (b.events.len() + b.would_haves.len()) > 1 {
            let keep_e = b.events.len() / 2;
            let keep_w = b.would_haves.len() / 2;
            b.events.truncate(keep_e);
            b.would_haves.truncate(keep_w);
            // `used` is in spool order, events and would-haves mixed: keep
            // the seqs whose items are still in the batch.
            let mut ne = 0;
            let mut nw = 0;
            used.retain(|seq| match spool.get(*seq).map(|i| i.kind) {
                Some(Kind::Event) if ne < keep_e => {
                    ne += 1;
                    true
                }
                Some(Kind::WouldHave) if nw < keep_w => {
                    nw += 1;
                    true
                }
                _ => false,
            });
            (body, _) = seal(&b, &self.key)?;
        }
        if !used.is_empty() {
            spool.set_batch(&b.batch_id, &used)?;
        }
        Ok(Some(Sealed {
            seqs: used,
            batch: b,
        }))
    }

    /// Sign a batch and post it.
    fn send(&mut self, b: &Batch) -> Result<(Response, usize), String> {
        let (body, sig) = seal(b, &self.key)?;
        let headers = [("Kora-Key", self.key.public_hex()), ("Kora-Signature", sig)];
        let resp = self.transport.post(BATCH_PATH, &body, &headers);
        self.away = match &resp {
            Ok(r) => is_outage(r).then_some(r.retry_after_s),
            Err(e) => (!e.starts_with(TLS_WHY)).then_some(None),
        };
        Ok((resp?, body.len()))
    }

    /// After a refusal: the queued heartbeats, on their own. `None` when
    /// there is none to send now.
    fn step_heartbeats(&mut self, now: i64, events: &mut Vec<Event>) -> Option<Step> {
        if !self.hb_backoff.ready(now) {
            return None;
        }
        let hbs = self.take_heartbeats();
        let last = hbs.last()?.seq;
        let batch = self.batch_of(format!("h-{now}-{last}"), now, hbs.clone());
        let resp = match self.send(&batch) {
            Ok((r, _)) => r,
            Err(e) => {
                self.requeue_heartbeats(hbs);
                self.hb_backoff.after(now, self.away);
                return Some(Step::Retry(e));
            }
        };
        let reply: Reply = serde_json::from_slice(&resp.body).unwrap_or_default();
        if matches!(resp.status, 400 | 409) && is_clock_refusal(&reply) {
            self.requeue_heartbeats(hbs);
            self.hb_backoff.fail(now);
            return Some(self.clock_refused(now, events));
        }
        Some(match resp.status {
            200..=299 => {
                self.taken += 1;
                self.hb_backoff.ok();
                self.heartbeats_reported = false;
                Step::Heartbeat {
                    orders: reply.orders,
                }
            }
            400 => {
                self.hb_backoff.fail(now);
                self.heartbeat_discarded(&reply_why(reply), events)
            }
            429 => {
                self.requeue_heartbeats(hbs);
                self.slow_down(now, resp.retry_after_s)
            }
            _ => {
                self.requeue_heartbeats(hbs);
                self.hb_backoff.after(now, self.away);
                Step::Retry(format!("{} to a heartbeat", answered(&resp)))
            }
        })
    }

    fn heartbeat_discarded(&mut self, why: &str, events: &mut Vec<Event>) -> Step {
        if !self.heartbeats_reported {
            self.heartbeats_reported = true;
            events.push(push_event(
                &self.device,
                Severity::Error,
                format!("Kora refused a heartbeat and it was discarded: {why}"),
            ));
        }
        Step::Retry(format!("Kora refused a heartbeat: {why}"))
    }

    fn slow_down(&mut self, now: i64, retry_after_s: Option<u64>) -> Step {
        let wait = retry_after_s.map_or(TOO_MANY_WAIT_MS, |s| {
            // never at once, whatever `Retry-After` says
            (i64::try_from(s.min(3600)).unwrap_or(3600) * 1000).max(2000)
        });
        self.slow.wait_until(now, now + wait);
        self.backoff.wait_until(now, now + wait);
        Step::Retry("Kora asked to slow down".into())
    }

    /// Try one held or parked item, when one is due. It goes on its own,
    /// so nothing else waits for it.
    fn step_probe(
        &mut self,
        spool: &Mutex<Spool>,
        now: i64,
        events: &mut Vec<Event>,
    ) -> Option<Step> {
        let (name, seq, was_parked, batch) = {
            let mut sp = spool.lock().ok()?;
            let held_shapes = sp.held_shapes();
            let mut names: BTreeSet<&str> = held_shapes.iter().map(String::as_str).collect();
            names.extend(sp.parked().map(|i| sp.shape_of(i)));
            let (name, seq) = names.into_iter().find_map(|name| {
                let probe = self
                    .probes
                    .entry(name.to_string())
                    .or_insert_with(|| Probe::new(self.max_backoff, now));
                if !probe.wait.ready(now) {
                    return None;
                }
                let held = sp.shape(name).held;
                let items: Vec<&Item> = sp
                    .peek(usize::MAX)
                    .into_iter()
                    .filter(|i| (held || sp.is_parked(i.seq)) && sp.shape_of(i) == name)
                    .collect();
                if items.is_empty() {
                    // Nothing to try: do not look through the spool at
                    // every step.
                    probe.wait.wait_until(now, now + PROBE_IDLE_MS);
                }
                probe.pick(&items).map(|seq| (name.to_string(), seq))
            })?;
            let item = sp.get(seq)?;
            let mut batch = self.batch_of(probe_id(item), now, Vec::new());
            if !matches!(add_item(&mut batch, item), Added::Yes) {
                // It does not parse: the same as in a batch.
                let _ = sp.ack(&[seq]);
                return None;
            }
            (name, seq, sp.is_parked(seq), batch)
        };
        self.probed = true;
        let sent = self.send(&batch);
        let away = self.away;
        let probe = self.probes.get_mut(&name)?;
        // no answer of hers: a later one says what became of it, unless
        // this item never gets one and the others wait behind it
        if away.is_some() {
            let times = match probe.unanswered.filter(|u| u.seq == seq) {
                Some(u) if u.taken == self.taken => u.times,
                Some(u) => u.times + 1,
                None => 1,
            };
            if times < MAX_UNANSWERED {
                probe.unanswered = Some(Unanswered {
                    seq,
                    times,
                    taken: self.taken,
                });
            } else {
                probe.unanswered = None;
                // one parked before stays so; a held one is not parked
                // while it is the path that fails
                if let Ok(mut sp) = spool.lock()
                    && (was_parked || self.silent_run < SILENT_LIMIT)
                {
                    if !sp.is_parked(seq) {
                        sp.set_parked(&[seq], true);
                    }
                    if self.silent.insert(seq) {
                        count_silent(&mut self.silent_run, &mut self.notes, &name);
                    }
                }
            }
        }
        let resp = match sent {
            Ok((r, _)) => r,
            Err(e) => {
                probe.wait.after(now, away);
                return Some(Step::Retry(e));
            }
        };
        if away.is_none() && resp.status != 429 {
            probe.unanswered = None;
        }
        if away.is_none() && answers_items(resp.status) {
            self.silent_run = 0;
        }
        let reply: Reply = serde_json::from_slice(&resp.body).unwrap_or_default();
        if matches!(resp.status, 400 | 409) && is_clock_refusal(&reply) {
            probe.wait.fail(now);
            return Some(self.clock_refused(now, events));
        }
        Some(match resp.status {
            200..=299 => {
                self.probes.remove(&name);
                self.taken += 1;
                self.silent.remove(&seq);
                if let Ok(mut sp) = spool.lock() {
                    if let Err(e) = sp.ack(&[seq]) {
                        events.push(spool_failed(&self.device, &e));
                    }
                    if was_parked {
                        // Kora takes what she refused: try them all again.
                        let again: Vec<u64> = sp
                            .parked()
                            .filter(|i| sp.shape_of(i) == name && !self.silent.contains(&i.seq))
                            .map(|i| i.seq)
                            .collect();
                        sp.set_parked(&again, false);
                        self.holds_reported.remove(&name);
                    }
                    sp.set_shape(&name, Shape::default());
                }
                self.cur_max = self.batch_max;
                self.backoff.ok();
                Step::Delivered {
                    items: 1,
                    orders: reply.orders,
                }
            }
            429 => self.slow_down(now, resp.retry_after_s),
            400 => {
                probe.wait.fail(now);
                Step::ProbeRefused(format!(
                    "Kora still refuses a {name} item: {}",
                    reply_why(reply)
                ))
            }
            _ => {
                probe.wait.after(now, away);
                Step::Retry(format!("{} to a {name} item", answered(&resp)))
            }
        })
    }

    /// A hold with nothing of its shape left in the spool (the cap dropped
    /// it) has nothing to try, and would be said in every heartbeat for ever
    /// (FT-1785). Its count of refusals stays, so one more holds it again.
    fn release_empty_holds(&mut self, spool: &Mutex<Spool>) {
        let Ok(mut sp) = spool.lock() else {
            return;
        };
        for name in sp.held_shapes() {
            if !sp.has_shape(&name) {
                let mut shape = sp.shape(&name);
                shape.held = false;
                sp.set_shape(&name, shape);
                self.probes.remove(&name);
            }
        }
    }

    /// The item to try on its own, sealed. While the path fails: one tried
    /// once, again under its id; else the newest not tried; else the one
    /// tried longest ago. Once it works: that last one. One that does not
    /// parse is dropped here, as sealing a batch drops it.
    fn pick_alone(&mut self, sp: &mut Spool, now: i64) -> Option<(u64, Batch)> {
        self.alone
            .retain(|s, _| sp.get(*s).is_some_and(|i| sp.open_to_send(i)));
        let failing = self.silent_run >= SILENT_LIMIT;
        loop {
            let oldest = self.alone.iter().min_by_key(|(_, a)| a.tried);
            let oldest = oldest.map(|(s, _)| *s);
            let seq = if failing {
                let once = self.alone.iter().find(|(_, a)| a.sends == 1);
                let fresh = || {
                    if self.alone.len() >= MAX_ALONE {
                        return None;
                    }
                    let open = sp.peek_open(usize::MAX);
                    let newest = open.iter().rev().find(|i| !self.alone.contains_key(&i.seq));
                    newest.map(|i| i.seq)
                };
                once.map(|(s, _)| *s).or_else(fresh).or(oldest)
            } else {
                oldest
            }?;
            let item = sp.get(seq)?;
            let mut batch = self.batch_of(probe_id(item), now, Vec::new());
            if matches!(add_item(&mut batch, item), Added::Yes) {
                return Some((seq, batch));
            }
            self.alone.remove(&seq);
            let _ = sp.ack(&[seq]);
        }
    }

    /// The batch being sent holds `seq`, which goes another way now: seal it
    /// again without.
    fn unseal(&mut self, spool: &Mutex<Spool>, seq: u64) {
        if !self.pending.as_ref().is_some_and(|p| p.seqs.contains(&seq)) {
            return;
        }
        if let Some(p) = self.pending.take() {
            self.requeue_heartbeats(p.batch.heartbeats);
        }
        if let Ok(mut sp) = spool.lock() {
            sp.clear_batch();
        }
    }

    /// The path for items gets no answer: try one item on its own, so that a
    /// few bad ones cannot hold the rest for ever. Its `batch_id` is the
    /// item's, so it is not taken twice.
    fn step_look(
        &mut self,
        spool: &Mutex<Spool>,
        now: i64,
        events: &mut Vec<Event>,
    ) -> Option<Step> {
        let (seq, batch) = {
            let mut sp = spool.lock().ok()?;
            self.pick_alone(&mut sp, now)?
        };
        self.probed = true;
        self.looks += 1;
        let sent = self.send(&batch);
        if self.away.is_some() {
            // she may have taken it: not in a batch, under another id
            self.unseal(spool, seq);
            let failing = self.silent_run >= SILENT_LIMIT;
            let taken = self.taken;
            let a = self.alone.entry(seq).or_default();
            a.sends += 1;
            a.tried = self.looks;
            if !failing {
                // other pushes get through: it is this item, in the end
                if a.times == 0 || a.taken != taken {
                    a.times += 1;
                    a.taken = taken;
                }
                if a.times >= MAX_UNANSWERED {
                    self.alone.remove(&seq);
                    let mut sp = spool.lock().ok()?;
                    let name = sp.shape_of(sp.get(seq)?).to_string();
                    sp.set_parked(&[seq], true);
                    if self.silent.insert(seq) {
                        count_silent(&mut self.silent_run, &mut self.notes, &name);
                    }
                }
            }
        }
        let resp = match sent {
            Ok((r, _)) => r,
            Err(e) => {
                self.backoff.after(now, self.away);
                return Some(Step::Retry(e));
            }
        };
        if self.away.is_none() && resp.status != 429 {
            self.alone.remove(&seq);
        }
        if self.away.is_none() && answers_items(resp.status) {
            self.silent_run = 0;
        }
        let reply: Reply = serde_json::from_slice(&resp.body).unwrap_or_default();
        if matches!(resp.status, 400 | 409) && is_clock_refusal(&reply) {
            return Some(self.clock_refused(now, events));
        }
        Some(match resp.status {
            200..=299 => {
                self.taken += 1;
                self.backoff.ok();
                self.unseal(spool, seq);
                if let Ok(mut sp) = spool.lock() {
                    if let Some(name) = sp.get(seq).map(|i| sp.shape_of(i).to_string()) {
                        sp.set_shape(&name, Shape::default());
                    }
                    if let Err(e) = sp.ack(&[seq]) {
                        events.push(spool_failed(&self.device, &e));
                    }
                }
                Step::Delivered {
                    items: 1,
                    orders: reply.orders,
                }
            }
            403 => self.not_taken(reply, now, events),
            429 => self.slow_down(now, resp.retry_after_s),
            _ => {
                self.backoff.after(now, self.away);
                Step::Retry(answered(&resp))
            }
        })
    }

    /// A 403: Kora does not take this device. The spool is kept.
    fn not_taken(&mut self, reply: Reply, now: i64, events: &mut Vec<Event>) -> Step {
        let state: String = reply
            .state
            .or(reply.error)
            .unwrap_or_else(|| "refused".into())
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .take(32)
            .collect();
        if !self.refused_reported {
            self.refused_reported = true;
            events.push(push_event(
                &self.device,
                Severity::Warning,
                format!("Kora does not take this device yet ({state}); keeping the spool"),
            ));
        }
        self.backoff.fail_capped(now, REFUSED_MAX_WAIT_MS);
        Step::Refused(state)
    }

    /// Send one batch (or wait). Self-events to record go to `events`.
    pub fn step(&mut self, spool: &Mutex<Spool>, now: i64, events: &mut Vec<Event>) -> Step {
        self.away = None;
        self.probed = false;
        self.release_empty_holds(spool);
        if !self.slow.ready(now) {
            return Step::Waiting;
        }
        // Nothing left to find: heartbeats travel in batches again.
        if self.trouble && spool.lock().is_ok_and(|s| s.peek_open(1).is_empty()) {
            self.trouble = false;
        }
        if self.trouble
            && let Some(s) = self.step_heartbeats(now, events)
        {
            return s;
        }
        if let Some(s) = self.step_probe(spool, now, events) {
            return s;
        }
        if !self.backoff.ready(now) {
            return Step::Waiting;
        }
        let failing = self.silent_run >= SILENT_LIMIT;
        let asked = std::mem::take(&mut self.look) && failing;
        // what was tried alone takes turns with the batches, once the path
        // works or when there is nothing else
        let turn = !self.alone.is_empty() && {
            self.alone_turn = !self.alone_turn;
            self.alone_turn
                && (!failing
                    || spool.lock().is_ok_and(|s| {
                        s.peek_open(self.alone.len() + 1)
                            .iter()
                            .all(|i| self.alone.contains_key(&i.seq))
                    }))
        };
        if (asked || turn)
            && let Some(s) = self.step_look(spool, now, events)
        {
            return s;
        }
        if self.pending.is_none() {
            let sealed = {
                let Ok(mut sp) = spool.lock() else {
                    self.backoff.fail(now);
                    return Step::Retry("spool lock".into());
                };
                self.seal_next(&mut sp, now)
            };
            match sealed {
                Ok(Some(s)) => self.pending = Some(s),
                Ok(None) => return Step::Idle,
                Err(e) => {
                    self.backoff.fail(now);
                    return Step::Retry(e);
                }
            }
        }
        let Some(p) = self.pending.as_mut() else {
            return Step::Idle;
        };
        // Stamped now, not when the batch was first made: a batch kept over
        // an outage or a wrong clock must not carry the old time.
        p.batch.sent_ms = now;
        let p = p.clone();
        let sent = self.send(&p.batch);
        if self.away.is_some()
            && !p.seqs.is_empty()
            && let Some(step) = self.batch_unanswered(spool, &p, now)
        {
            return step;
        }
        let (resp, sent_len) = match sent {
            Ok(x) => x,
            Err(e) => {
                self.backoff.after(now, self.away);
                return Step::Retry(e);
            }
        };
        if self.away.is_none() && !p.seqs.is_empty() && answers_items(resp.status) {
            self.silent_run = 0;
        }
        let reply: Reply = serde_json::from_slice(&resp.body).unwrap_or_default();
        let mut done = |me: &mut Pusher| {
            me.pending = None;
            if let Ok(mut sp) = spool.lock() {
                // Kora takes these shapes: their counts start again.
                let shapes: BTreeSet<String> = p
                    .seqs
                    .iter()
                    .filter_map(|s| sp.get(*s).map(|i| sp.shape_of(i).to_string()))
                    .collect();
                for name in shapes {
                    sp.set_shape(&name, Shape::default());
                }
                if let Err(e) = sp.ack(&p.seqs) {
                    events.push(push_event(
                        &me.device,
                        Severity::Error,
                        format!("spool: {e}"),
                    ));
                }
                sp.clear_batch();
            }
        };
        if matches!(resp.status, 400 | 409) && is_clock_refusal(&reply) {
            return self.clock_refused(now, events);
        }
        match resp.status {
            200..=299 => {
                done(self);
                self.taken += 1;
                self.backoff.ok();
                self.refused_reported = false;
                self.clock_reported = false;
                if !p.batch.heartbeats.is_empty() {
                    self.heartbeats_reported = false;
                }
                if !p.seqs.is_empty() {
                    // Grow again step by step: a jump to the full batch
                    // would hit the next refused item and halve all over.
                    self.cur_max = (self.cur_max * 2).min(self.batch_max);
                    self.trouble = false;
                }
                Step::Delivered {
                    items: p.seqs.len(),
                    orders: reply.orders,
                }
            }
            400 => self.bad_batch(spool, p, reply_why(reply), now, events),
            403 => self.not_taken(reply, now, events),
            413 => {
                // Not taken: seal again, smaller, under a new id. The
                // heartbeats go back in the queue.
                self.pending = None;
                if let Ok(mut sp) = spool.lock() {
                    sp.clear_batch();
                }
                self.requeue_heartbeats(p.batch.heartbeats.clone());
                if p.seqs.len() <= 1 {
                    // Already one item (or none): it can get no smaller.
                    // Drop that item so it cannot block the spool, say so,
                    // and back off instead of asking again at once.
                    let mut dropped = 0;
                    if !p.seqs.is_empty()
                        && let Ok(mut sp) = spool.lock()
                    {
                        match sp.ack(&p.seqs) {
                            Ok(()) => dropped = p.seqs.len(),
                            Err(e) => events.push(push_event(
                                &self.device,
                                Severity::Error,
                                format!("spool: {e}"),
                            )),
                        }
                    }
                    events.push(push_event(
                        &self.device,
                        Severity::Error,
                        if dropped > 0 {
                            format!(
                                "Kora refused a one-item batch as too large ({} bytes); the item was dropped",
                                sent_len
                            )
                        } else {
                            format!(
                                "Kora refused a batch with no spool items as too large ({} bytes)",
                                sent_len
                            )
                        },
                    ));
                    self.backoff.fail(now);
                    return Step::Dropped("one item too large for Kora".into());
                }
                self.cur_max = (self.cur_max / 2).clamp(1, p.seqs.len() / 2);
                Step::Retry("batch too large; halving".into())
            }
            429 => self.slow_down(now, resp.retry_after_s),
            _ => {
                self.backoff.after(now, self.away);
                Step::Retry(answered(&resp))
            }
        }
    }
    /// Kora says the clocks disagree: keep everything, try again (at most a
    /// minute apart, so a corrected clock is used quickly).
    fn clock_refused(&mut self, now: i64, events: &mut Vec<Event>) -> Step {
        let why = "Kora refused the batch: this device's clock and Kora's are too far apart; \
                   check the time (NTP). The spool is kept";
        if !self.clock_reported {
            self.clock_reported = true;
            events.push(push_event(&self.device, Severity::Warning, why.into()));
        }
        self.backoff.fail_capped(now, REFUSED_MAX_WAIT_MS);
        Step::Retry(why.into())
    }

    /// A 400 that is not about the clock. Nothing leaves the spool; an item
    /// refused on its own is parked.
    fn bad_batch(
        &mut self,
        spool: &Mutex<Spool>,
        p: Sealed,
        why: String,
        now: i64,
        events: &mut Vec<Event>,
    ) -> Step {
        // Seal again, under a new id.
        self.pending = None;
        let Ok(mut sp) = spool.lock() else {
            self.backoff.fail(now);
            return Step::Retry("spool lock".into());
        };
        sp.clear_batch();
        let items = p.seqs.len();
        if items == 0 {
            // Heartbeats alone: nothing to keep, the next one replaces them.
            self.backoff.fail(now);
            return self.heartbeat_discarded(&why, events);
        }
        self.trouble = true;
        // The shortest wait, not a growing one: halving ends in an item
        // parked, and what Kora does take must not wait behind the search.
        self.backoff.ok();
        self.backoff.fail(now);
        if !p.batch.heartbeats.is_empty() {
            self.requeue_heartbeats(p.batch.heartbeats);
            return Step::Retry(format!(
                "Kora refused a batch; trying the heartbeats on their own: {why}"
            ));
        }
        if items > 1 {
            self.cur_max = items / 2;
            return Step::Retry(format!(
                "Kora refused a batch; halving to find the item: {why}"
            ));
        }
        self.cur_max = 1;
        let Some(item) = p.seqs.first().and_then(|s| sp.get(*s)) else {
            return Step::Retry(why);
        };
        let name = sp.shape_of(item).to_string();
        let mut shape = sp.shape(&name);
        sp.set_parked(&p.seqs, true);
        shape.refused = shape.refused.saturating_add(1);
        if shape.refused >= PARK_LIMIT && !shape.held {
            shape.held = true;
            self.probes
                .insert(name.clone(), Probe::new(self.max_backoff, now));
            // The other shapes go on, soon and in full batches.
            self.cur_max = self.batch_max;
            if self.holds_reported.insert(name.clone()) {
                events.push(push_event(
                    &self.device,
                    Severity::Error,
                    format!(
                        "holding {name} items in the spool: Kora refused {PARK_LIMIT} in a row. \
                         They are tried again now and then: {why}"
                    ),
                ));
            }
        }
        sp.set_shape(&name, shape);
        Step::Parked(why)
    }
}

/// The `batch_id` of one item tried on its own: the same on every try, so
/// that Kora takes it once even when her answer is lost (FT-1376). The
/// number alone starts again after the spool has been empty, so what the
/// item says is in it too.
fn probe_id(it: &Item) -> String {
    let body = it.body.to_string();
    // FNV-1a: it must not change with the compiler, as std's hash may
    let hash = body.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("p-{}-{hash:016x}", it.seq)
}

/// Whether an answer says Kora is away: her proxy's 502 or 504, or a 503
/// that is not one of her own failures. A 503 with her error word, as when
/// her store does not take the batch, is a refusal unless the word is
/// `restarting`.
fn is_outage(r: &Response) -> bool {
    match r.status {
        502 | 504 => true,
        503 => serde_json::from_slice::<Reply>(&r.body)
            .ok()
            .and_then(|reply| reply.error)
            .is_none_or(|e| e == "restarting"),
        _ => false,
    }
}

/// `Kora answered HTTP n`, with her error word on a 503.
fn answered(r: &Response) -> String {
    let word: String = serde_json::from_slice::<Reply>(&r.body)
        .ok()
        .and_then(|reply| reply.error)
        .filter(|_| r.status == 503)
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(32)
        .collect();
    if word.is_empty() {
        format!("Kora answered HTTP {}", r.status)
    } else {
        format!("Kora answered HTTP {} ({word})", r.status)
    }
}

/// Whether an item went into a batch.
enum Added {
    Yes,
    /// It does not parse.
    Junk,
    /// The batch has its most of this kind.
    Full,
}

fn add_item(b: &mut Batch, it: &Item) -> Added {
    let ok = match it.kind {
        Kind::Event if b.events.len() < MAX_EVENTS => {
            serde_json::from_value::<Event>(it.body.clone())
                .map(|e| b.events.push(e))
                .is_ok()
        }
        Kind::WouldHave if b.would_haves.len() < MAX_WOULD_HAVES => {
            serde_json::from_value::<WouldHave>(it.body.clone())
                .map(|w| b.would_haves.push(w))
                .is_ok()
        }
        _ => return Added::Full,
    };
    if ok { Added::Yes } else { Added::Junk }
}

/// Kora's words for a 400, safe to log.
fn reply_why(r: Reply) -> String {
    r.message
        .or(r.error)
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect()
}

/// Is this refusal about `sent_ms`? Kora says `clock_skew`; an older Kora
/// only has the words of its shape check.
fn is_clock_refusal(r: &Reply) -> bool {
    r.error.as_deref() == Some("clock_skew")
        || r.message
            .as_deref()
            .is_some_and(|m| m.starts_with("sent_ms is too far"))
}
