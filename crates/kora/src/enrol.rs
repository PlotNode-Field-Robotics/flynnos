//! Enrolment: which Tentacle key speaks for which FlynnOS device.
//!
//! A Tentacle makes its own Ed25519 key and posts signed batches naming a
//! device record (`DV-13`). The first time Kora sees a key for a device it
//! records it as **waiting** (the post is refused, 403). Only Flynn moves it
//! to **enrolled**: the owner action `flynnosd owner kora accept DV-13
//! <fingerprint>` (local root, RL-55). From then on that key, and only that
//! key, is taken for that device. Accepting a new key for a device retires
//! the old one (`replaced`); `kora-refuse` turns a waiting key away for good
//! and `kora-revoke` ends an enrolled one.
//!
//! The device must be an existing device record on the list (the caller
//! checks that against the ledger at accept time); Kora never makes device
//! records. The file is `<data>/kora/enrol.json`, 0600. An accept or a
//! refuse is written before it counts: a failed write is an error and
//! changes nothing. A revoke takes trust away, so it holds at once whether
//! or not it can be written; a failed write is reported, and running it
//! again writes it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::batch::{hex, key_fingerprint, parse_key};
use crate::files;

/// Most waiting keys kept. When full, the waiting key first seen longest
/// ago is forgotten, but never one seen in the last [`WAITING_FRESH_MS`]; if
/// none can go, the new key is refused unrecorded. So a flood of new keys
/// cannot push out a real Tentacle that is still knocking.
pub const MAX_WAITING: usize = 32;
/// A waiting key seen this recently is never forgotten to make room.
pub const WAITING_FRESH_MS: i64 = 10 * 60_000;
/// Most entries of any state.
pub const MAX_ENTRIES: usize = 512;
/// The shortest fingerprint prefix an accept may name.
pub const MIN_PREFIX: usize = 8;
/// A waiting key's `last_seen_ms` is written (and logged) at most this
/// often; in between it is kept in memory only.
pub const WRITE_EVERY_MS: i64 = 60_000;
/// The waiting/unknown path's budget across all keys: writes of the
/// enrolment file per minute (a token bucket of this size, refilled
/// evenly over the minute). Past it, nothing is written.
pub const WRITES_PER_MIN: u32 = 30;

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

/// What [`Enrolments::standing`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seen {
    pub standing: Standing,
    /// Worth a log line: a key recorded now, or a waiting key whose last
    /// write was more than [`WRITE_EVERY_MS`] ago (and was written now).
    pub noteworthy: bool,
}

/// A token bucket: `cap` tokens, refilled at `cap` per minute.
#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens_milli: i64,
    at_ms: i64,
}

impl Bucket {
    const UNIT: i64 = 1000;

    fn full(now_ms: i64) -> Bucket {
        Bucket {
            tokens_milli: i64::from(WRITES_PER_MIN) * Self::UNIT,
            at_ms: now_ms,
        }
    }

    /// Take one token if there is one.
    fn take(&mut self, now_ms: i64) -> bool {
        let cap = i64::from(WRITES_PER_MIN) * Self::UNIT;
        let dt = now_ms.saturating_sub(self.at_ms).max(0);
        // cap tokens per 60 000 ms: cap * UNIT / 60 000 milli-tokens per ms
        let refill = dt
            .saturating_mul(i64::from(WRITES_PER_MIN))
            .saturating_mul(Self::UNIT)
            / 60_000;
        self.tokens_milli = self.tokens_milli.saturating_add(refill).min(cap);
        self.at_ms = self.at_ms.max(now_ms);
        if self.tokens_milli >= Self::UNIT {
            self.tokens_milli -= Self::UNIT;
            true
        } else {
            false
        }
    }
}

/// The registry, kept in memory and written through on every decision.
#[derive(Debug)]
pub struct Enrolments {
    path: PathBuf,
    entries: Vec<Enrolment>,
    /// The waiting/unknown path's write budget.
    bucket: Option<Bucket>,
    /// When each waiting key was last written, by `device/key`; the file's
    /// `last_seen_ms` may lag behind memory by up to [`WRITE_EVERY_MS`].
    written_ms: std::collections::HashMap<String, i64>,
    /// Revokes that hold in memory and are not on disk yet: device to the
    /// revoked key's fingerprint. Any write that works clears it.
    unwritten_revokes: std::collections::BTreeMap<String, String>,
}

impl Enrolments {
    /// Load `<dir>/enrol.json` (missing: empty).
    pub fn load(dir: &Path) -> Result<Enrolments, String> {
        let path = dir.join("enrol.json");
        let entries = match files::read_capped(&path, 4 << 20) {
            Ok(b) => {
                let f: File =
                    serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", path.display()))?;
                f.entries
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let written_ms = entries
            .iter()
            .filter(|e| e.state == EnrolState::Waiting)
            .map(|e| (format!("{}/{}", e.device, e.key), e.last_seen_ms))
            .collect();
        Ok(Enrolments {
            path,
            entries,
            bucket: None,
            written_ms,
            unwritten_revokes: Default::default(),
        })
    }

    fn save(&mut self) -> Result<(), String> {
        let f = File {
            v: 1,
            entries: self.entries.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&f).map_err(|e| e.to_string())?;
        files::write_atomic(&self.path, &bytes)
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        self.unwritten_revokes.clear();
        Ok(())
    }

    /// Make `entries` the registry only if they can be written: an accept
    /// or refuse that is not on disk would be undone by a restart, so a
    /// failed write leaves everything as it was and says so.
    fn commit(&mut self, entries: Vec<Enrolment>) -> Result<(), String> {
        let old = std::mem::replace(&mut self.entries, entries);
        self.save().map_err(|e| {
            self.entries = old;
            format!(
                "not written, so nothing changed, now or after a restart: the keys are as they were; run it again once the disk can be written ({e})"
            )
        })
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

    /// When the key (64 hex) was enrolled for `device`, if it is the
    /// enrolled one now. Accepting a key again moves this.
    pub fn enrolled_since(&self, device: &str, key_hex: &str) -> Option<i64> {
        self.entries
            .iter()
            .find(|e| e.device == device && e.key == key_hex && e.state == EnrolState::Enrolled)
            .map(|e| e.decided_ms.unwrap_or(0))
    }

    /// Is `key` the enrolled key of `device`? Read only: nothing is
    /// recorded.
    pub fn is_enrolled(&self, device: &str, key: &[u8; 32]) -> bool {
        let k = hex(key);
        self.entries
            .iter()
            .any(|e| e.device == device && e.key == k && e.state == EnrolState::Enrolled)
    }

    /// The device `key` is enrolled for. Read only.
    pub fn device_of_key(&self, key: &[u8; 32]) -> Option<String> {
        let k = hex(key);
        self.entries
            .iter()
            .find(|e| e.key == k && e.state == EnrolState::Enrolled)
            .map(|e| e.device.clone())
    }

    /// Is `key` enrolled for any device? Read only.
    pub fn key_enrolled_anywhere(&self, key: &[u8; 32]) -> bool {
        let k = hex(key);
        self.entries
            .iter()
            .any(|e| e.key == k && e.state == EnrolState::Enrolled)
    }

    fn take_token(&mut self, now_ms: i64) -> bool {
        self.bucket
            .get_or_insert_with(|| Bucket::full(now_ms))
            .take(now_ms)
    }

    /// A post signed by `key` (already verified) for `device`: what it is.
    ///
    /// An unknown key is recorded as waiting. The waiting/unknown path does
    /// as little as it can, since anyone with a key pair reaches it: a known
    /// waiting key is written (fsync and rename) only when its last write
    /// is more than [`WRITE_EVERY_MS`] old; every write on this path takes a
    /// token from a global bucket ([`WRITES_PER_MIN`]) first, and without
    /// one nothing is written and a new key is refused unrecorded. A key
    /// already in the file for another device (waiting, enrolled or
    /// decided) is refused unrecorded: one key speaks for one device, so a
    /// key holds at most one waiting slot. A device waits on one key at a
    /// time: a new key for a device already waiting on another key that is
    /// still knocking (within [`WAITING_FRESH_MS`]) is refused unrecorded;
    /// one gone quiet is replaced by the new key.
    pub fn standing(&mut self, device: &str, key: &[u8; 32], now_ms: i64) -> Seen {
        let quiet = |standing| Seen {
            standing,
            noteworthy: false,
        };
        let k = hex(key);
        if let Some(i) = self
            .entries
            .iter()
            .position(|e| e.device == device && e.key == k)
        {
            let e = &mut self.entries[i];
            // last seen is kept in memory for every state
            e.last_seen_ms = e.last_seen_ms.max(now_ms);
            match e.state {
                EnrolState::Enrolled => return quiet(Standing::Enrolled),
                EnrolState::Waiting => {}
                _ => return quiet(Standing::Refused),
            }
            e.attempts = e.attempts.saturating_add(1);
            let wk = format!("{device}/{k}");
            let last_write = self.written_ms.get(&wk).copied().unwrap_or(i64::MIN);
            if now_ms.saturating_sub(last_write) <= WRITE_EVERY_MS || !self.take_token(now_ms) {
                return quiet(Standing::Waiting);
            }
            self.written_ms.insert(wk, now_ms);
            let _ = self.save();
            return Seen {
                standing: Standing::Waiting,
                noteworthy: true,
            };
        }
        // one key speaks for one device: a key known for another device
        // (waiting there, enrolled there, or decided) is not recorded again
        // here, so one key holds at most one waiting slot
        if self.entries.iter().any(|e| e.key == k) {
            return quiet(Standing::Refused);
        }
        // one device waits on one key: first come wins while it still
        // knocks; one gone quiet makes way for the new key
        let mut same_device = None;
        for (i, e) in self.entries.iter().enumerate() {
            if e.device == device && e.state == EnrolState::Waiting {
                if now_ms.saturating_sub(e.last_seen_ms) <= WAITING_FRESH_MS {
                    return quiet(Standing::Refused);
                }
                same_device.get_or_insert(i);
            }
        }
        let waiting = self
            .entries
            .iter()
            .filter(|e| e.state == EnrolState::Waiting)
            .count();
        let evict = if same_device.is_some() {
            same_device
        } else if waiting >= MAX_WAITING {
            // the waiting key first seen longest ago, unless it is fresh
            let Some(i) = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| {
                    e.state == EnrolState::Waiting
                        && now_ms.saturating_sub(e.last_seen_ms) > WAITING_FRESH_MS
                })
                .min_by_key(|(_, e)| (e.first_seen_ms, e.last_seen_ms))
                .map(|(i, _)| i)
            else {
                // full of keys still knocking: refused, unrecorded
                return quiet(Standing::Refused);
            };
            Some(i)
        } else {
            None
        };
        if evict.is_none() && self.entries.len() >= MAX_ENTRIES {
            // past the cap a new key is refused unrecorded
            return quiet(Standing::Refused);
        }
        if !self.take_token(now_ms) {
            return quiet(Standing::Refused);
        }
        if let Some(i) = evict {
            let gone = self.entries.remove(i);
            self.written_ms
                .remove(&format!("{}/{}", gone.device, gone.key));
        }
        self.entries.push(Enrolment {
            device: device.to_string(),
            key: k.clone(),
            fingerprint: key_fingerprint(key),
            state: EnrolState::Waiting,
            first_seen_ms: now_ms,
            last_seen_ms: now_ms,
            attempts: 1,
            decided_ms: None,
        });
        self.written_ms.insert(format!("{device}/{k}"), now_ms);
        let _ = self.save();
        Seen {
            standing: Standing::Waiting,
            noteworthy: true,
        }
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
        let mut next = self.entries.clone();
        for e in next.iter_mut() {
            if e.device == device && e.state == EnrolState::Enrolled {
                e.state = EnrolState::Replaced;
                e.decided_ms = Some(now_ms);
            }
        }
        let e = &mut next[i];
        e.state = EnrolState::Enrolled;
        e.decided_ms = Some(now_ms);
        let fp = e.fingerprint.clone();
        self.commit(next)?;
        Ok(fp)
    }

    /// Flynn turns a waiting key away.
    pub fn refuse(&mut self, device: &str, prefix: &str, now_ms: i64) -> Result<String, String> {
        let i = self.pick(device, prefix, EnrolState::Waiting)?;
        let mut next = self.entries.clone();
        let e = &mut next[i];
        e.state = EnrolState::Refused;
        e.decided_ms = Some(now_ms);
        let fp = e.fingerprint.clone();
        self.commit(next)?;
        Ok(fp)
    }

    /// Flynn ends a device's enrolled key. It stops being trusted at once;
    /// returns its fingerprint and whether that could be written. After a
    /// failed write, revoking again writes it.
    pub fn revoke(
        &mut self,
        device: &str,
        now_ms: i64,
    ) -> Result<(String, Result<(), String>), String> {
        let enrolled = self
            .entries
            .iter_mut()
            .find(|e| e.device == device && e.state == EnrolState::Enrolled);
        let fp = match enrolled {
            Some(e) => {
                e.state = EnrolState::Revoked;
                e.decided_ms = Some(now_ms);
                e.fingerprint.clone()
            }
            None => self
                .unwritten_revokes
                .get(device)
                .cloned()
                .ok_or_else(|| format!("{device} has no enrolled Tentacle key"))?,
        };
        let written = self.save();
        if written.is_err() {
            self.unwritten_revokes
                .insert(device.to_string(), fp.clone());
        }
        Ok((fp, written))
    }
}
