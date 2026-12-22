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
//! * a clock refusal (`error: "clock_skew"`, or an older Kora's 400 about
//!   `sent_ms`) keeps everything and retries with backoff. `sent_ms` is
//!   stamped, and the batch signed, at every send, so a kept batch goes
//!   through once the clock is right;
//! * any other 400 always backs off (FT-1570). The batch is halved until
//!   the refused item is alone, then that item moves to the spool's
//!   quarantine file (size capped: a full one does delete, lowest severity
//!   first). After [`QUARANTINE_LIMIT`] items in a row with nothing
//!   delivered the pusher asks whether Kora takes anything at all: a
//!   heartbeat-only batch, or an item further back. If either is accepted
//!   the head items are bad and quarantining goes on; if not, the spool is
//!   held with the long backoff and asked again;
//! * after a refusal, heartbeats travel on their own, with their own
//!   backoff, so they keep flowing whenever Kora takes them;
//! * heartbeats taken for a batch go back in the queue if the batch cannot
//!   be sealed or Kora answers 413 or 400 with items; a batch of heartbeats
//!   alone that Kora refuses with a 400 is discarded (the next heartbeat replaces them);
//! * orders only ever reach `tentacle-act` through [`gate`], and at most
//!   [`MAX_ACT_IN_FLIGHT`] run at once ([`ActSlots`]); the rest are refused
//!   with a self-event. Kora's reply carries none yet.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use kora_core::wire::Mode;
use kora_core::{Event, Heartbeat, Order, Severity, Source, WouldHave};
use serde::Deserialize;

use crate::config::Act;
use crate::keys::DeviceKey;
use crate::spool::{Item, Kind, Spool};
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
/// Most items quarantined one after another, with no spool item delivered
/// in between, before the pusher holds the spool instead. A few bad events
/// in a row happen (one collector writing one bad shape); more than this
/// looks like a Kora and a Tentacle that do not agree, where every item
/// would be refused.
pub const QUARANTINE_LIMIT: u32 = 5;
/// The event field that marks the self-event about a quarantined item, so a
/// refused one does not make another.
const REFUSAL_FIELD: &str = "refusal";
/// A full quarantine dropping items is reported at most this often when the
/// refused item was itself a refusal report.
const EVICTION_REPORT_MS: i64 = 10 * 60_000;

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
        E::Io(e) => format!("network error ({:?})", e.kind()),
        E::Tls(_) | E::Rustls(_) => "TLS error".into(),
        E::BodyExceedsLimit(_) => "reply too large".into(),
        _ => "request failed".into(),
    }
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

/// A failing push is written to the Tentacle's own log (stderr, so the
/// journal) at most this often while the reason stays the same.
pub const PUSH_LOG_REPEAT_MS: i64 = 10 * 60_000;
/// And at most this often when the reason changes.
pub const PUSH_LOG_MIN_GAP_MS: i64 = 60_000;

/// Which push outcomes go to the Tentacle's own log (FT-839): the first
/// failure with its reason, a changed reason or a reminder while it keeps
/// failing (rate limited, so a long outage does not flood the log), and
/// the first success after failures.
#[derive(Debug, Clone, Default)]
pub struct PushLog {
    failing_since_ms: Option<i64>,
    failures: u64,
    last_line_ms: i64,
    last_why: String,
}

impl PushLog {
    /// A failed try at `now_ms`: the line to log, if one is due.
    pub fn failed(&mut self, now_ms: i64, why: &str) -> Option<String> {
        self.failures += 1;
        let Some(since) = self.failing_since_ms else {
            self.failing_since_ms = Some(now_ms);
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
        if (changed && gap >= PUSH_LOG_MIN_GAP_MS) || gap >= PUSH_LOG_REPEAT_MS {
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

    /// A delivered batch at `now_ms`: a line when it follows failures.
    pub fn delivered(&mut self, now_ms: i64) -> Option<String> {
        let since = self.failing_since_ms.take()?;
        let line = format!(
            "push to Kora works again after {} failed tries over {}s",
            self.failures,
            now_ms.saturating_sub(since).max(0) / 1000
        );
        self.failures = 0;
        self.last_why.clear();
        Some(line)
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

/// One sealed batch, sent until Kora answers for it.
#[derive(Debug, Clone)]
struct Sealed {
    seqs: Vec<u64>,
    /// Not yet signed: `sent_ms` is stamped at every send.
    batch: Batch,
    /// An item from further back, sent to see whether Kora takes anything.
    probe: bool,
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
    /// Kora refused one item alone: it was moved to the quarantine file.
    Quarantined(String),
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
    holding_reported: bool,
    heartbeats_reported: bool,
    eviction_reported_ms: Option<i64>,
    /// Kora has refused a batch and no head item has been taken since:
    /// heartbeats travel on their own.
    trouble: bool,
    /// The next items batch is a probe.
    probe_next: bool,
    /// Probes refused so far, so that the next one tries another item.
    probes_refused: usize,
    /// The wait of the heartbeats that travel on their own.
    hb_backoff: Backoff,
    /// Kora's 429: nothing at all is sent before this.
    slow: Backoff,
    /// Heartbeats waiting to go (the newest [`MAX_HEARTBEATS`]).
    pub heartbeats: Arc<Mutex<Vec<Heartbeat>>>,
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
            holding_reported: false,
            heartbeats_reported: false,
            eviction_reported_ms: None,
            trouble: false,
            probe_next: false,
            probes_refused: 0,
            hb_backoff: Backoff::new(Duration::from_millis(REFUSED_MAX_WAIT_MS.unsigned_abs())),
            slow: Backoff::new(max_backoff),
            heartbeats: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Queue a heartbeat (keeping the newest [`MAX_HEARTBEATS`]).
    pub fn heartbeat(&self, hb: Heartbeat) {
        if let Ok(mut v) = self.heartbeats.lock() {
            v.push(hb);
            let extra = v.len().saturating_sub(MAX_HEARTBEATS);
            v.drain(..extra);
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
            Some((id, seqs)) => (Some(id), seqs),
            None => (
                None,
                spool.peek(self.cur_max).iter().map(|i| i.seq).collect(),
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

    /// One item from further back than the head, alone: from another
    /// collector first, the newest first, another one after each refusal.
    fn seal_probe(&mut self, spool: &mut Spool, now: i64) -> Result<Option<Sealed>, String> {
        let collector = |i: &Item| (i.kind, i.body["source"].clone());
        let seq = {
            let all = spool.peek(usize::MAX);
            let Some((head, rest)) = all.split_first() else {
                return Ok(None);
            };
            let head = collector(head);
            let mut order: Vec<(bool, u64)> = rest
                .iter()
                .rev()
                .map(|i| (collector(i) == head, i.seq))
                .collect();
            // Stable: the newest first within each.
            order.sort_by_key(|(same, _)| *same);
            match order.len() {
                0 => return Ok(None),
                n => order[self.probes_refused % n].1,
            }
        };
        let sealed = self.seal_with(spool, now, None, vec![seq], Vec::new())?;
        Ok(sealed.map(|s| Sealed { probe: true, ..s }))
    }

    fn seal_with(
        &mut self,
        spool: &mut Spool,
        now: i64,
        id: Option<String>,
        seqs: Vec<u64>,
        hbs: Vec<Heartbeat>,
    ) -> Result<Option<Sealed>, String> {
        let mut b = Batch {
            v: BATCH_V,
            device: self.device.clone(),
            batch_id: String::new(),
            sent_ms: now,
            events: Vec::new(),
            heartbeats: hbs,
            would_haves: Vec::new(),
        };
        let mut used = Vec::new();
        let mut junk = Vec::new();
        for seq in seqs {
            let Some(it) = spool.get(seq) else { continue };
            match it.kind {
                Kind::Event if b.events.len() < MAX_EVENTS => {
                    match serde_json::from_value::<Event>(it.body.clone()) {
                        Ok(e) => b.events.push(e),
                        Err(_) => junk.push(seq),
                    }
                }
                Kind::WouldHave if b.would_haves.len() < MAX_WOULD_HAVES => {
                    match serde_json::from_value::<WouldHave>(it.body.clone()) {
                        Ok(w) => b.would_haves.push(w),
                        Err(_) => junk.push(seq),
                    }
                }
                _ => continue,
            }
            if !junk.contains(&seq) {
                used.push(seq);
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
            probe: false,
        }))
    }

    /// Sign a batch and post it.
    fn send(&self, b: &Batch) -> Result<(Response, usize), String> {
        let (body, sig) = seal(b, &self.key)?;
        let headers = [("Kora-Key", self.key.public_hex()), ("Kora-Signature", sig)];
        let resp = self.transport.post(BATCH_PATH, &body, &headers)?;
        Ok((resp, body.len()))
    }

    /// After a refusal: the queued heartbeats, on their own. `None` when
    /// there is none to send now.
    fn step_heartbeats(
        &mut self,
        spool: &Mutex<Spool>,
        now: i64,
        events: &mut Vec<Event>,
    ) -> Option<Step> {
        if !self.hb_backoff.ready(now) {
            return None;
        }
        let hbs = self.take_heartbeats();
        let last = hbs.last()?.seq;
        let batch = Batch {
            v: BATCH_V,
            device: self.device.clone(),
            batch_id: format!("h-{now}-{last}"),
            sent_ms: now,
            events: Vec::new(),
            heartbeats: hbs.clone(),
            would_haves: Vec::new(),
        };
        let resp = match self.send(&batch) {
            Ok((r, _)) => r,
            Err(e) => {
                self.requeue_heartbeats(hbs);
                self.hb_backoff.fail(now);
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
                self.hb_backoff.ok();
                self.heartbeats_reported = false;
                // Kora takes something: the items it refuses are bad.
                if let Ok(mut sp) = spool.lock()
                    && sp.refused_streak() >= QUARANTINE_LIMIT
                {
                    sp.set_refused_streak(0);
                    self.probe_next = false;
                    self.backoff.ok();
                }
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
            s => {
                self.requeue_heartbeats(hbs);
                self.hb_backoff.fail(now);
                Step::Retry(format!("Kora answered HTTP {s} to a heartbeat"))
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
            i64::try_from(s.min(3600)).unwrap_or(3600) * 1000
        });
        self.slow.wait_until(now, now + wait);
        self.backoff.wait_until(now, now + wait);
        Step::Retry("Kora asked to slow down".into())
    }

    /// Send one batch (or wait). Self-events to record go to `events`.
    pub fn step(&mut self, spool: &Mutex<Spool>, now: i64, events: &mut Vec<Event>) -> Step {
        if !self.slow.ready(now) {
            return Step::Waiting;
        }
        // Still so after a restart in the middle of it.
        if !self.trouble && spool.lock().is_ok_and(|s| s.refused_streak() > 0) {
            self.trouble = true;
        }
        if self.trouble
            && let Some(s) = self.step_heartbeats(spool, now, events)
        {
            return s;
        }
        if !self.backoff.ready(now) {
            return Step::Waiting;
        }
        if self.pending.is_none() {
            let sealed = {
                let Ok(mut sp) = spool.lock() else {
                    self.backoff.fail(now);
                    return Step::Retry("spool lock".into());
                };
                let probe = if std::mem::take(&mut self.probe_next) {
                    self.seal_probe(&mut sp, now)
                } else {
                    Ok(None)
                };
                match probe {
                    Ok(None) => self.seal_next(&mut sp, now),
                    other => other,
                }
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
        let (resp, sent_len) = match self.send(&p.batch) {
            Ok(x) => x,
            Err(e) => {
                self.backoff.fail(now);
                return Step::Retry(e);
            }
        };
        let reply: Reply = serde_json::from_slice(&resp.body).unwrap_or_default();
        let mut done = |me: &mut Pusher| {
            me.pending = None;
            if let Ok(mut sp) = spool.lock() {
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
                self.backoff.ok();
                self.refused_reported = false;
                self.clock_reported = false;
                if !p.batch.heartbeats.is_empty() {
                    self.heartbeats_reported = false;
                }
                if !p.probe {
                    self.cur_max = self.batch_max;
                }
                if !p.seqs.is_empty() {
                    // A probe shows only that Kora takes something; the
                    // head may still be bad.
                    self.trouble = p.probe;
                    self.probe_next = false;
                    self.probes_refused = 0;
                    self.holding_reported = false;
                    if let Ok(mut sp) = spool.lock() {
                        sp.set_refused_streak(0);
                    }
                }
                Step::Delivered {
                    items: p.seqs.len(),
                    orders: reply.orders,
                }
            }
            400 => self.bad_batch(spool, p, reply_why(reply), now, events),
            403 => {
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
            s => {
                self.backoff.fail(now);
                Step::Retry(format!("Kora answered HTTP {s}"))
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

    /// A 400 that is not about the clock. An item leaves the spool only by
    /// moving to quarantine, once it has been refused alone.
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
        if p.probe {
            self.probes_refused += 1;
            self.backoff.fail(now);
            return self.holding(why, events);
        }
        let holding = sp.refused_streak() >= QUARANTINE_LIMIT;
        if holding {
            self.backoff.fail(now);
        } else {
            self.backoff.fail_capped(now, REFUSED_MAX_WAIT_MS);
        }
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
        if holding {
            // Ask next whether Kora takes something else.
            if sp.depth() > 1 {
                self.probe_next = true;
                return Step::Retry(format!("Kora refused an item again: {why}"));
            }
            return self.holding(why, events);
        }
        // Do not report the refusal of a refusal report.
        let own = p.seqs.iter().any(|s| {
            sp.get(*s)
                .is_some_and(|i| i.body["fields"].get(REFUSAL_FIELD).is_some())
        });
        let lost = match sp.quarantine(&p.seqs) {
            Ok(lost) => lost,
            // It stays in the spool.
            Err(e) => return Step::Retry(format!("cannot quarantine a refused item: {e}")),
        };
        let streak = sp.refused_streak().saturating_add(1);
        sp.set_refused_streak(streak);
        let full = if lost > 0 {
            format!(" (quarantine full: {lost} items dropped from it)")
        } else {
            String::new()
        };
        let report = if !own {
            Some(format!(
                "Kora refused an item; it was moved to quarantine{full}: {why}"
            ))
        } else if lost > 0
            && self
                .eviction_reported_ms
                .is_none_or(|t| now < t || now - t >= EVICTION_REPORT_MS)
        {
            self.eviction_reported_ms = Some(now);
            Some(format!(
                "quarantine full: {} items dropped from it so far",
                sp.quarantine_dropped()
            ))
        } else {
            None
        };
        if let Some(msg) = report {
            events.push(
                push_event(&self.device, Severity::Error, msg)
                    .with_field(REFUSAL_FIELD, "quarantine"),
            );
        }
        Step::Quarantined(why)
    }

    /// Kora takes nothing: say so once, and keep the spool.
    fn holding(&mut self, why: String, events: &mut Vec<Event>) -> Step {
        if !self.holding_reported {
            self.holding_reported = true;
            events.push(push_event(
                &self.device,
                Severity::Error,
                format!(
                    "Kora refused {QUARANTINE_LIMIT} items in a row and takes nothing else: \
                     Tentacle and Kora do not agree; holding the spool: {why}"
                ),
            ));
        }
        Step::Retry(format!("Kora refuses every item; holding the spool: {why}"))
    }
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
