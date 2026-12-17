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
//!   and waits long; 400 is a bug on this side, so the batch is dropped and
//!   reported; 429 waits for `Retry-After`; 413 halves the batch, and when
//!   the batch is already down to one item that one item is dropped with a
//!   self-event and the pusher backs off (no hot loop); anything else
//!   retries with backoff;
//! * heartbeats taken for a batch go back in the queue if the batch cannot
//!   be sealed or Kora answers 413, so none are lost;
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
use crate::spool::{Kind, Spool};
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
        self.until_ms = now_ms + self.cur_ms + jitter;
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

    /// May it try now?
    pub fn ready(&self, now_ms: i64) -> bool {
        now_ms >= self.until_ms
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
        let gap = now_ms.saturating_sub(self.last_line_ms);
        let changed = why != self.last_why;
        if (changed && gap >= PUSH_LOG_MIN_GAP_MS) || gap >= PUSH_LOG_REPEAT_MS {
            self.last_line_ms = now_ms;
            self.last_why = why.to_string();
            return Some(format!(
                "push to Kora still failing ({} tries over {}s): {why}",
                self.failures,
                now_ms.saturating_sub(since) / 1000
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
            now_ms.saturating_sub(since) / 1000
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
    /// The heartbeats in it, put back in the queue if Kora answers 413.
    heartbeats: Vec<Heartbeat>,
    body: Vec<u8>,
    sig: String,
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
    /// Kora said the batch was malformed: it was dropped.
    Dropped(String),
    /// Kora does not take this device yet (403): the spool is kept.
    Refused(String),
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
        let hbs: Vec<Heartbeat> = if resumed.is_some() {
            Vec::new()
        } else {
            self.heartbeats
                .lock()
                .map(|mut v| std::mem::take(&mut *v))
                .unwrap_or_default()
        };
        let res = self.seal_with(spool, now, resumed, hbs.clone());
        if res.is_err() {
            self.requeue_heartbeats(hbs);
        }
        res
    }

    fn seal_with(
        &mut self,
        spool: &mut Spool,
        now: i64,
        resumed: Option<(String, Vec<u64>)>,
        hbs: Vec<Heartbeat>,
    ) -> Result<Option<Sealed>, String> {
        let (id, seqs) = match resumed {
            Some((id, seqs)) => (Some(id), seqs),
            None => (
                None,
                spool.peek(self.cur_max).iter().map(|i| i.seq).collect(),
            ),
        };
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
        let (mut body, mut sig) = seal(&b, &self.key)?;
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
            (body, sig) = seal(&b, &self.key)?;
        }
        if !used.is_empty() {
            spool.set_batch(&b.batch_id, &used)?;
        }
        Ok(Some(Sealed {
            seqs: used,
            heartbeats: b.heartbeats,
            body,
            sig,
        }))
    }

    /// Send one batch (or wait). Self-events to record go to `events`.
    pub fn step(&mut self, spool: &Mutex<Spool>, now: i64, events: &mut Vec<Event>) -> Step {
        if !self.backoff.ready(now) {
            return Step::Waiting;
        }
        if self.pending.is_none() {
            let sealed = {
                let Ok(mut sp) = spool.lock() else {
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
        let Some(p) = self.pending.clone() else {
            return Step::Idle;
        };
        let headers = [
            ("Kora-Key", self.key.public_hex()),
            ("Kora-Signature", p.sig.clone()),
        ];
        let resp = match self.transport.post(BATCH_PATH, &p.body, &headers) {
            Ok(r) => r,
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
        match resp.status {
            200..=299 => {
                done(self);
                self.backoff.ok();
                self.cur_max = self.batch_max;
                self.refused_reported = false;
                Step::Delivered {
                    items: p.seqs.len(),
                    orders: reply.orders,
                }
            }
            400 => {
                done(self);
                let why: String = reply
                    .message
                    .or(reply.error)
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(200)
                    .collect();
                events.push(push_event(
                    &self.device,
                    Severity::Error,
                    format!("Kora refused a batch as malformed and it was dropped: {why}"),
                ));
                Step::Dropped(why)
            }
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
                self.requeue_heartbeats(p.heartbeats.clone());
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
                                p.body.len()
                            )
                        } else {
                            format!(
                                "Kora refused a batch with no spool items as too large ({} bytes)",
                                p.body.len()
                            )
                        },
                    ));
                    self.backoff.fail(now);
                    return Step::Dropped("one item too large for Kora".into());
                }
                self.cur_max = (self.cur_max / 2).clamp(1, p.seqs.len() / 2);
                Step::Retry("batch too large; halving".into())
            }
            429 => {
                let wait = resp.retry_after_s.map_or(TOO_MANY_WAIT_MS, |s| {
                    i64::try_from(s.min(3600)).unwrap_or(3600) * 1000
                });
                self.backoff.until_ms = now + wait;
                Step::Retry("Kora asked to slow down".into())
            }
            s => {
                self.backoff.fail(now);
                Step::Retry(format!("Kora answered HTTP {s}"))
            }
        }
    }
}
