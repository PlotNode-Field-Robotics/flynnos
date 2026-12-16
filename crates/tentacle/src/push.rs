//! Pushing to Kora: signed batches over HTTPS (ureq, rustls on ring, no
//! openssl), with backoff, and the gate in front of `tentacle-act`.
//!
//! **The batch contract** (for Kora's ingest):
//!
//! * `POST <kora.url>/v1/tentacle/batch`, `Content-Type: application/json`;
//! * headers `X-Kora-Device: <device id>`, `X-Kora-Key: <device public key,
//!   hex>`, `X-Kora-Signature: <ed25519 signature, hex>` over
//!   [`BATCH_DOMAIN`] followed by the exact body bytes;
//! * body: a [`Batch`] (`v` = [`BATCH_V`]); events, would-haves and act
//!   results are in spool order, and `heartbeat` rides along when due;
//! * any 2xx acknowledges every item in it (items carry `seq`, so a
//!   repeated batch after a lost reply is recognisable); 413 halves the
//!   next batch; anything else is retried with backoff;
//! * the reply may carry `{"orders": [Order...]}`; orders only ever reach
//!   `tentacle-act` through [`gate`].

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use kora_core::wire::Mode;
use kora_core::{Heartbeat, Order};
use serde::{Deserialize, Serialize};

use crate::config::Act;
use crate::keys::DeviceKey;
use crate::spool::{Item, Kind};
use crate::util::hex;

/// The domain tag in front of a batch body when it is signed, so a batch
/// signature can never be replayed as anything else.
pub const BATCH_DOMAIN: &[u8] = b"kora-batch/1\n";
/// Schema version of [`Batch`].
pub const BATCH_V: u32 = 1;
/// The ingest path under `kora.url`.
pub const BATCH_PATH: &str = "/v1/tentacle/batch";

/// One spooled item as it travels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Spooled {
    /// The spool sequence number.
    pub seq: u64,
    /// The item.
    pub item: serde_json::Value,
}

/// A batch to Kora.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Batch {
    /// [`BATCH_V`].
    pub v: u32,
    /// The device id.
    pub device: String,
    /// The device public key, hex (also in the header).
    pub key: String,
    /// When it was sent, unix ms.
    pub sent_ms: i64,
    /// The Tentacle's version.
    pub tentacle_version: String,
    /// Events.
    #[serde(default)]
    pub events: Vec<Spooled>,
    /// Plans it would have run.
    #[serde(default)]
    pub would_haves: Vec<Spooled>,
    /// `tentacle-act` results.
    #[serde(default)]
    pub act_results: Vec<Spooled>,
    /// The heartbeat, when one is due.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heartbeat: Option<Heartbeat>,
}

/// Kora's reply.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Reply {
    /// Signed orders (only run through the gate).
    #[serde(default)]
    pub orders: Vec<Order>,
}

/// Build a batch from spool items.
pub fn build(
    device: &str,
    key: &DeviceKey,
    now_ms: i64,
    items: &[&Item],
    hb: Option<Heartbeat>,
) -> Batch {
    let mut b = Batch {
        v: BATCH_V,
        device: device.to_string(),
        key: key.public_hex(),
        sent_ms: now_ms,
        tentacle_version: crate::VERSION.to_string(),
        events: Vec::new(),
        would_haves: Vec::new(),
        act_results: Vec::new(),
        heartbeat: hb,
    };
    for it in items {
        let s = Spooled {
            seq: it.seq,
            item: it.body.clone(),
        };
        match it.kind {
            Kind::Event => b.events.push(s),
            Kind::WouldHave => b.would_haves.push(s),
            Kind::ActResult => b.act_results.push(s),
        }
    }
    b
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

/// The HTTP side, behind a trait for tests.
pub trait Transport: Send {
    /// POST `body` to `path`: (status, reply body). Err carries no secret.
    fn post(
        &self,
        path: &str,
        body: &[u8],
        headers: &[(&'static str, String)],
    ) -> Result<(u16, Vec<u8>), String>;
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
    ) -> Result<(u16, Vec<u8>), String> {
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
        let reply = resp
            .body_mut()
            .with_config()
            .limit(1024 * 1024)
            .read_to_vec()
            .unwrap_or_default();
        Ok((status, reply))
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

/// Run `tentacle-act` with the order on stdin; its JSON result.
pub fn run_act(argv: &[String], order: &Order, timeout: Duration) -> serde_json::Value {
    let fail = |why: &str| serde_json::json!({"v": 1, "order": order.id, "ok": false, "refused": why, "dry_run": false, "steps": []});
    let Some((prog, args)) = argv.split_first() else {
        return fail("no act_command");
    };
    let Ok(input) = serde_json::to_vec(order) else {
        return fail("cannot encode the order");
    };
    let child = Command::new(prog)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return fail(&format!("cannot start tentacle-act: {}", e.kind())),
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(&input);
    }
    let mut out = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        if let Some(o) = out.as_mut() {
            let _ = o.take(256 * 1024).read_to_end(&mut b);
        }
        b
    });
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() >= timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return fail("tentacle-act timed out");
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => return fail("tentacle-act wait failed"),
        }
    }
    let bytes = reader.join().unwrap_or_default();
    serde_json::from_slice(&bytes).unwrap_or_else(|_| fail("tentacle-act gave no JSON"))
}
