//! The batch a Tentacle posts to Kora (`kora-batch/1`), shared by both
//! sides so there is one type (FT-815).
//!
//! ```text
//! POST /kora/v1/ingest
//! Kora-Key:       <64 hex: the Tentacle's Ed25519 public key>
//! Kora-Signature: <128 hex: Ed25519 over BATCH_DOMAIN followed by the exact body bytes>
//! Content-Type:   application/json
//!
//! {"v":1,"device":"DV-13","batch_id":"b-...","sent_ms":...,
//!  "events":[Event...],"heartbeats":[Heartbeat...],"would_haves":[WouldHave...]}
//! ```
//!
//! The signature covers the raw body, so there is no canonical-JSON step to
//! get wrong on either side. Signing and checking signatures need a crypto
//! library and live in the Tentacle and in Kora; this module holds the type,
//! the caps and the shape check, which are pure logic. Every item must name
//! the batch's device (or, for a watcher's events only, a subject of its
//! accepted grant, through a source the grant allows,
//! [`Batch::check_with`]); anything wrong refuses the whole batch.

use serde::{Deserialize, Serialize};

use crate::grant::Grant;
use crate::wire::{Event, Heartbeat, WouldHave};

/// Schema version of [`Batch`].
pub const BATCH_V: u32 = 1;
/// The domain tag in front of the body bytes a batch signature covers, so a
/// batch signature can never be replayed as an order signature or anything
/// else.
pub const BATCH_DOMAIN: &[u8] = b"kora-batch/1\n";
/// The ingest path under Kora's base URL.
pub const BATCH_PATH: &str = "/kora/v1/ingest";
/// The largest body taken.
pub const MAX_BODY: usize = 4 * 1024 * 1024;
/// Most events in one batch.
pub const MAX_EVENTS: usize = 2000;
/// Most heartbeats in one batch.
pub const MAX_HEARTBEATS: usize = 16;
/// Most would-haves in one batch.
pub const MAX_WOULD_HAVES: usize = 256;
/// Longest batch id.
pub const MAX_BATCH_ID: usize = 128;
/// How far a batch's `sent_ms` may be from Kora's clock (a Tentacle that
/// was offline sends late, but not by more than this).
pub const MAX_SKEW_MS: i64 = 24 * 3_600_000;

/// One batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    /// Schema version, [`BATCH_V`].
    pub v: u32,
    /// The FlynnOS device id (`DV-13`).
    pub device: String,
    /// Unique per batch: a batch sent again (a retry) is taken once.
    pub batch_id: String,
    /// When the Tentacle sent it, unix ms.
    pub sent_ms: i64,
    /// Events.
    #[serde(default)]
    pub events: Vec<Event>,
    /// Heartbeats.
    #[serde(default)]
    pub heartbeats: Vec<Heartbeat>,
    /// Plans the Tentacle would have run.
    #[serde(default)]
    pub would_haves: Vec<WouldHave>,
}

/// Is this a batch id Kora takes? Letters, digits, `-`, `_`, `.`.
pub fn valid_batch_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_BATCH_ID
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Is this a FlynnOS device id (`DV-13`)? Only the canonical spelling:
/// digits with no leading zero, so `DV-007` and `DV-7` can never be two
/// names for one device (a watched device sits in one grant only).
pub fn valid_device(s: &str) -> bool {
    s.len() > 3
        && s.len() <= 16
        && s.starts_with("DV-")
        && !s[3..].starts_with('0')
        && s[3..].bytes().all(|b| b.is_ascii_digit())
}

impl Batch {
    /// The shape check: known version, a device id, a batch id, sizes
    /// within the caps, every item valid by kora-core's own check and about
    /// the batch's device, and `sent_ms` near `now_ms`. The message never
    /// echoes item content.
    pub fn check(&self, now_ms: i64) -> Result<(), String> {
        self.check_with(now_ms, None)
    }

    /// [`Batch::check`] for a watcher (FT-821): an event may also be about
    /// a subject of `grant`, when its source is one the grant's scopes
    /// allow ([`Grant::allows`]) and the grant's watcher is the batch's
    /// device. `grant` must be the watcher's **stored, accepted** grant as
    /// Kora holds it, never anything from the posted body. Heartbeats and
    /// would-haves must still be about the batch's own device: a watched
    /// device has no heartbeat and no act path. Anything else refuses the
    /// whole batch.
    pub fn check_with(&self, now_ms: i64, grant: Option<&Grant>) -> Result<(), String> {
        let grant = grant.filter(|g| g.watcher == self.device);
        if self.v != BATCH_V {
            return Err(format!("unknown batch version {}", self.v));
        }
        if !valid_device(&self.device) {
            return Err("device must be a FlynnOS device id like DV-13".into());
        }
        if !valid_batch_id(&self.batch_id) {
            return Err("bad batch_id".into());
        }
        if self.sent_ms.abs_diff(now_ms) > MAX_SKEW_MS.unsigned_abs() {
            return Err("sent_ms is too far from Kora's clock".into());
        }
        if self.events.len() > MAX_EVENTS
            || self.heartbeats.len() > MAX_HEARTBEATS
            || self.would_haves.len() > MAX_WOULD_HAVES
        {
            return Err("too many items in one batch".into());
        }
        for (i, e) in self.events.iter().enumerate() {
            e.check()
                .map_err(|err| format!("event {i}: {}", err.message))?;
            if e.device != self.device {
                let Some(g) = grant.filter(|g| g.covers(&e.device)) else {
                    return Err(format!("event {i} is about another device"));
                };
                if !g.allows(e.source) {
                    return Err(format!(
                        "event {i} has a source its watcher grant does not allow"
                    ));
                }
            }
        }
        for (i, h) in self.heartbeats.iter().enumerate() {
            h.check()
                .map_err(|err| format!("heartbeat {i}: {}", err.message))?;
            if h.device != self.device {
                return Err(format!("heartbeat {i} is about another device"));
            }
        }
        for (i, w) in self.would_haves.iter().enumerate() {
            check_would_have(w).map_err(|m| format!("would_have {i}: {m}"))?;
            if w.device != self.device {
                return Err(format!("would_have {i} is about another device"));
            }
        }
        Ok(())
    }
}

/// The caps a [`WouldHave`] in a batch must keep.
pub fn check_would_have(w: &WouldHave) -> Result<(), String> {
    use crate::wire::{MAX_ID, MAX_MESSAGE, WOULD_HAVE_V, safe_arg};
    if w.v != WOULD_HAVE_V {
        return Err(format!("unknown would-have version {}", w.v));
    }
    let id_ok = |s: &str| !s.is_empty() && s.len() <= MAX_ID && !s.chars().any(char::is_control);
    if !id_ok(&w.id) || !id_ok(&w.playbook) || !id_ok(&w.key) {
        return Err("bad id, playbook or key".into());
    }
    if w.explain.len() > MAX_MESSAGE
        || w.expected.len() > MAX_MESSAGE
        || w.trigger.message.len() > MAX_MESSAGE
    {
        return Err("text too long".into());
    }
    if w.actions.len() > 64 || w.preconditions.len() > 64 || w.notes.len() > 64 {
        return Err("too many actions, preconditions or notes".into());
    }
    for s in &w.actions {
        if !crate::playbook::ACTION_VERBS.contains(&s.verb.as_str())
            && !crate::playbook::ESCALATE_VERBS.contains(&s.verb.as_str())
        {
            return Err("an action verb is not on the allowlist".into());
        }
        if s.args.len() > 16 || s.args.iter().any(|a| a != "<blocked>" && !safe_arg(a)) {
            return Err("an action argument is not safe".into());
        }
    }
    Ok(())
}
