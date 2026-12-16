//! The watcher grant request (`kora-grant/1`, FT-821 W2).
//!
//! A device that can't run an agent (a TV stick) is **watched** by one that
//! can. The watcher is a normal enrolled Tentacle. It asks Kora, once, to be
//! allowed to report *about* a fixed list of other devices (its subjects).
//! Flynn accepts the request as an owner action; until then it waits and
//! changes nothing.
//!
//! ```text
//! POST /kora/v1/grant
//! Kora-Key:       <64 hex: the watcher's Ed25519 public key>
//! Kora-Signature: <128 hex: Ed25519 over GRANT_DOMAIN followed by the exact body bytes>
//! Content-Type:   application/json
//!
//! {"v":1,"watcher":"DV-6","subjects":["DV-10","DV-11","DV-12"],
//!  "scopes":["probe","ha_state","adb"],"made_ms":...}
//! ```
//!
//! The signature has its own domain tag, so a grant signature can never be
//! replayed as a batch ([`crate::batch::BATCH_DOMAIN`]) or an order. Signing
//! and checking signatures need a crypto library and live in the Tentacle
//! and in Kora; this module holds the type, the caps and the shape check,
//! which are pure logic.
//!
//! A grant only ever widens what a key may **report about**. It never lets a
//! key speak as a subject: a batch is still about the watcher's own device,
//! and [`crate::Batch::check_with`] takes events (never heartbeats or
//! would-haves) about a subject, only from a source whose scope
//! ([`scope_for`]) the grant holds. Who the watcher is, which subjects are
//! ready device records without a key of their own, and that a subject sits
//! in at most one active grant are Kora's checks, because they need its
//! enrolment and grant stores.

use serde::{Deserialize, Serialize};

use crate::batch::{MAX_SKEW_MS, valid_device};
use crate::wire::Source;

/// Schema version of [`Grant`].
pub const GRANT_V: u32 = 1;
/// The domain tag in front of the body bytes a grant signature covers.
pub const GRANT_DOMAIN: &[u8] = b"kora-grant/1\n";
/// The grant request path under Kora's base URL.
pub const GRANT_PATH: &str = "/kora/v1/grant";
/// The largest grant body taken.
pub const MAX_GRANT_BODY: usize = 16 * 1024;
/// Most subjects one watcher may ask for.
pub const MAX_SUBJECTS: usize = 32;
/// How far a grant's `made_ms` may be from Kora's clock (the same window as
/// a batch).
pub const MAX_GRANT_SKEW_MS: i64 = MAX_SKEW_MS;

/// The fixed list of things a watcher may say it watches with. A scope names
/// a way of looking, never a way of acting:
///
/// * `probe`: a TCP connect to a known port (no secrets, no payload);
/// * `ha_state`: an entity's state and availability read from Home Assistant;
/// * `adb`: the fixed, read-only ADB sweep through Home Assistant.
pub const SCOPES: &[&str] = &["probe", "ha_state", "adb"];

/// The scope an event source needs when the event is about a subject.
/// Each source maps to at most one scope; a source with none (the journal,
/// the kernel, systemd, Docker, SMART, packages) can never be about a
/// watched device.
///
/// * [`Source::Network`]: `probe` (reachability, a TCP connect);
/// * [`Source::App`]: `ha_state` (an entity's state read from Home
///   Assistant's API);
/// * [`Source::Metrics`]: `adb` (the numbers the ADB sweep parses: storage,
///   memory, uptime, crash counts).
pub fn scope_for(source: Source) -> Option<&'static str> {
    match source {
        Source::Network => Some("probe"),
        Source::App => Some("ha_state"),
        Source::Metrics => Some("adb"),
        Source::Journal
        | Source::Kmsg
        | Source::Udev
        | Source::Systemd
        | Source::Docker
        | Source::Smart
        | Source::Packages => None,
    }
}

/// One grant request: "let my key report about these devices".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    /// Schema version, [`GRANT_V`].
    pub v: u32,
    /// The watcher's own device id: the device its key is enrolled as.
    pub watcher: String,
    /// The devices it asks to report about.
    pub subjects: Vec<String>,
    /// How it watches them, each from [`SCOPES`].
    pub scopes: Vec<String>,
    /// When the watcher made the request, unix ms.
    pub made_ms: i64,
}

impl Grant {
    /// The shape check: known version, device ids, at least one and at most
    /// [`MAX_SUBJECTS`] subjects with no repeats and not the watcher itself,
    /// at least one scope with every scope on [`SCOPES`] and no repeats, and
    /// `made_ms` near `now_ms`. The message never echoes request content.
    pub fn check(&self, now_ms: i64) -> Result<(), String> {
        if self.v != GRANT_V {
            return Err(format!("unknown grant version {}", self.v));
        }
        if !valid_device(&self.watcher) {
            return Err("watcher must be a FlynnOS device id like DV-6".into());
        }
        if self.subjects.is_empty() || self.subjects.len() > MAX_SUBJECTS {
            return Err(format!("a grant names 1 to {MAX_SUBJECTS} subjects"));
        }
        for (i, s) in self.subjects.iter().enumerate() {
            if !valid_device(s) {
                return Err(format!("subject {i} is not a FlynnOS device id"));
            }
            if *s == self.watcher {
                return Err("a watcher can't watch itself".into());
            }
            if self.subjects[..i].contains(s) {
                return Err(format!("subject {i} is named twice"));
            }
        }
        if self.scopes.is_empty() {
            return Err("a grant names at least one scope".into());
        }
        for (i, s) in self.scopes.iter().enumerate() {
            if !SCOPES.contains(&s.as_str()) {
                return Err(format!("scope {i} is not on the scope list"));
            }
            if self.scopes[..i].contains(s) {
                return Err(format!("scope {i} is named twice"));
            }
        }
        if self.made_ms.abs_diff(now_ms) > MAX_GRANT_SKEW_MS.unsigned_abs() {
            return Err("made_ms is too far from Kora's clock".into());
        }
        Ok(())
    }

    /// Is `device` one of this grant's subjects?
    pub fn covers(&self, device: &str) -> bool {
        self.subjects.iter().any(|s| s == device)
    }

    /// May an event from `source` be about a subject under this grant?
    /// Only when the source's scope ([`scope_for`]) is one of the grant's.
    pub fn allows(&self, source: Source) -> bool {
        scope_for(source).is_some_and(|want| self.scopes.iter().any(|s| s == want))
    }
}

/// The exact bytes a grant signature covers: [`GRANT_DOMAIN`] followed by
/// the raw body.
pub fn signed_message(body: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(GRANT_DOMAIN.len() + body.len());
    m.extend_from_slice(GRANT_DOMAIN);
    m.extend_from_slice(body);
    m
}
