//! Enrolment: which Tentacle key speaks for which FlynnOS device.
//!
//! A Tentacle makes its own Ed25519 key and posts signed batches naming a
//! device record (`DV-13`). The first time Kora sees a key for a device it
//! records it as **waiting** (the post is refused, 403). Only Flynn moves it
//! to **enrolled**: the owner action `flynnosd owner kora-accept DV-13
//! <fingerprint>` (local root, RL-55). From then on that key, and only that
//! key, is taken for that device. Accepting a new key for a device retires
//! the old one (`replaced`); `kora-refuse` turns a waiting key away for good
//! and `kora-revoke` ends an enrolled one.
//!
//! The device must be an existing device record on the list (the caller
//! checks that against the ledger at accept time); Kora never makes device
//! records. The file is `<data>/kora/enrol.json`, 0600.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::batch::{hex, key_fingerprint, parse_key};
use crate::files;

/// Most waiting keys kept; the oldest waiting one is forgotten past this, so
/// a stranger with a valid signature cannot grow the file.
pub const MAX_WAITING: usize = 32;
/// Most entries of any state.
pub const MAX_ENTRIES: usize = 512;
/// The shortest fingerprint prefix an accept may name.
pub const MIN_PREFIX: usize = 8;

/// Where a key stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrolState {
    /// Seen, not yet accepted: its posts are refused.
    Waiting,
    /// Flynn accepted it: its posts are taken.
    Enrolled,
    /// Flynn turned it away: refused for good.
    Refused,
    /// A newer key for the same device was accepted.
    Replaced,
    /// Flynn ended it.
    Revoked,
}

impl EnrolState {
    pub fn as_str(self) -> &'static str {
        match self {
            EnrolState::Waiting => "waiting",
            EnrolState::Enrolled => "enrolled",
            EnrolState::Refused => "refused",
            EnrolState::Replaced => "replaced",
            EnrolState::Revoked => "revoked",
        }
    }
}

/// One key for one device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Enrolment {
    /// The device record (`DV-13`).
    pub device: String,
    /// The public key, 64 hex.
    pub key: String,
    /// The short fingerprint people compare ([`key_fingerprint`]).
    pub fingerprint: String,
    pub state: EnrolState,
    pub first_seen_ms: i64,
    pub last_seen_ms: i64,
    /// Refused posts while waiting.
    #[serde(default)]
    pub attempts: u64,
    /// When Flynn decided (accept, refuse, revoke).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_ms: Option<i64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    v: u32,
    entries: Vec<Enrolment>,
}

/// What a key is for a device right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Take its posts.
    Enrolled,
    /// Waiting for Flynn (just recorded, or already waiting).
    Waiting,
    /// Refused, replaced or revoked.
    Refused,
}

/// The registry, kept in memory and written through on every change.
#[derive(Debug)]
pub struct Enrolments {
    path: PathBuf,
    entries: Vec<Enrolment>,
}

impl Enrolments {
    /// Load `<dir>/enrol.json` (missing: empty).
    pub fn load(dir: &Path) -> Result<Enrolments, String> {
        let path = dir.join("enrol.json");
        let entries = match files::read_capped(&path, 4 << 20) {
            Ok(b) => {
                let f: File = serde_json::from_slice(&b)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
                f.entries
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Ok(Enrolments { path, entries })
    }

    fn save(&self) -> Result<(), String> {
        let f = File {
            v: 1,
            entries: self.entries.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&f).map_err(|e| e.to_string())?;
        files::write_atomic(&self.path, &bytes).map_err(|e| format!("{}: {e}", self.path.display()))
    }

    /// Every entry.
    pub fn all(&self) -> &[Enrolment] {
        &self.entries
    }

    /// The enrolled key of a device, if any.
    pub fn enrolled_key(&self, device: &str) -> Option<[u8; 32]> {
        self.entries
            .iter()
            .find(|e| e.device == device && e.state == EnrolState::Enrolled)
            .and_then(|e| parse_key(&e.key))
    }

    /// Devices with an enrolled key.
    pub fn enrolled_devices(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|e| e.state == EnrolState::Enrolled)
            .map(|e| e.device.clone())
            .collect()
    }

    /// A post signed by `key` (already verified) for `device`: what it is.
    /// An unknown key is recorded as waiting.
    pub fn standing(&mut self, device: &str, key: &[u8; 32], now_ms: i64) -> Standing {
        let k = hex(key);
        if let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| e.device == device && e.key == k)
        {
            let s = match e.state {
                EnrolState::Enrolled => Standing::Enrolled,
                EnrolState::Waiting => {
                    e.attempts = e.attempts.saturating_add(1);
                    Standing::Waiting
                }
                _ => Standing::Refused,
            };
            // last seen is kept for every state; written for waiting only
            // (an enrolled device's liveness is its heartbeats)
            e.last_seen_ms = now_ms;
            if s == Standing::Waiting {
                let _ = self.save();
            }
            return s;
        }
        let waiting: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.state == EnrolState::Waiting)
            .map(|(i, _)| i)
            .collect();
        if waiting.len() >= MAX_WAITING
            && let Some(&oldest) = waiting
                .iter()
                .min_by_key(|i| self.entries[**i].last_seen_ms)
        {
            self.entries.remove(oldest);
        }
        if self.entries.len() >= MAX_ENTRIES {
            // past the cap a new key is refused unrecorded
            return Standing::Refused;
        }
        self.entries.push(Enrolment {
            device: device.to_string(),
            key: k,
            fingerprint: key_fingerprint(key),
            state: EnrolState::Waiting,
            first_seen_ms: now_ms,
            last_seen_ms: now_ms,
            attempts: 1,
            decided_ms: None,
        });
        let _ = self.save();
        Standing::Waiting
    }

    fn pick(&self, device: &str, prefix: &str, want: EnrolState) -> Result<usize, String> {
        let prefix = prefix.trim().to_ascii_lowercase();
        if prefix.len() < MIN_PREFIX || !prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!(
                "name the key by at least {MIN_PREFIX} hex of its fingerprint (see kora-waiting)"
            ));
        }
        let hits: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                e.device == device && e.state == want && e.fingerprint.starts_with(&prefix)
            })
            .map(|(i, _)| i)
            .collect();
        match hits.as_slice() {
            [i] => Ok(*i),
            [] => Err(format!(
                "no {} Tentacle key for {device} has a fingerprint starting {prefix}",
                want.as_str()
            )),
            _ => Err("more than one key matches: give more of the fingerprint".into()),
        }
    }

    /// Flynn accepts a waiting key. Any key enrolled before for the device
    /// is replaced. Returns the fingerprint accepted.
    pub fn accept(&mut self, device: &str, prefix: &str, now_ms: i64) -> Result<String, String> {
        let i = self.pick(device, prefix, EnrolState::Waiting)?;
        for e in self.entries.iter_mut() {
            if e.device == device && e.state == EnrolState::Enrolled {
                e.state = EnrolState::Replaced;
                e.decided_ms = Some(now_ms);
            }
        }
        let e = &mut self.entries[i];
        e.state = EnrolState::Enrolled;
        e.decided_ms = Some(now_ms);
        let fp = e.fingerprint.clone();
        self.save()?;
        Ok(fp)
    }

    /// Flynn turns a waiting key away.
    pub fn refuse(&mut self, device: &str, prefix: &str, now_ms: i64) -> Result<String, String> {
        let i = self.pick(device, prefix, EnrolState::Waiting)?;
        let e = &mut self.entries[i];
        e.state = EnrolState::Refused;
        e.decided_ms = Some(now_ms);
        let fp = e.fingerprint.clone();
        self.save()?;
        Ok(fp)
    }

    /// Flynn ends a device's enrolled key.
    pub fn revoke(&mut self, device: &str, now_ms: i64) -> Result<String, String> {
        let e = self
            .entries
            .iter_mut()
            .find(|e| e.device == device && e.state == EnrolState::Enrolled)
            .ok_or_else(|| format!("{device} has no enrolled Tentacle key"))?;
        e.state = EnrolState::Revoked;
        e.decided_ms = Some(now_ms);
        let fp = e.fingerprint.clone();
        self.save()?;
        Ok(fp)
    }
}
