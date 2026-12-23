//! Watcher grants (FT-821 W3): which enrolled key may report **about**
//! which other devices.
//!
//! A device that can't run an agent (a TV stick) is watched by one that
//! can. The watcher posts a signed `kora-grant/1` request
//! ([`kora_core::grant`]) to `/kora/v1/grant`. Kora records it as
//! **waiting**; only Flynn's owner action makes it **active**. From then
//! on the watcher's batches may carry events about the grant's subjects,
//! each stored with `via` = the watcher.
//!
//! The rules (brief part 4):
//!
//! * Only an **enrolled** key may ask, and only for its own device.
//! * A grant is bound to the watcher's key: when that key is replaced or
//!   revoked, the grant ends with it ([`Grants::end_for_watcher`]), and an
//!   active grant is only ever used with the key it was made with.
//! * It is bound to that key's **time** too (`key_since_ms`, when Flynn
//!   enrolled it): a key accepted again starts with no grants, even one
//!   whose ending never reached the disk ([`Grants::end_stale`]).
//! * A subject must be a ready device record with **no enrolled key of its
//!   own**, and in **at most one** active grant. A subject that later
//!   enrols its own key drops out of the grant at once (Kora filters it at
//!   ingest).
//! * A new request replaces the watcher's waiting one; the active grant
//!   stays until the new one is accepted, which replaces it.
//!
//! The file is `<data>/kora/grants.json`, 0600, written through on every
//! change. It fails closed: what widens or records a grant changes memory
//! only after the write succeeds, and a grant ending with its key ends in
//! memory whether or not the write does. The subjects used at ingest come from here only, never from a
//! posted body.

use std::path::{Path, PathBuf};

use kora_core::grant::Grant;
use serde::{Deserialize, Serialize};

use crate::batch::hex;
use crate::files;

/// Hex digits in a grant fingerprint. An owner accept or refuse names all
/// of them.
pub const FINGERPRINT_LEN: usize = 16;
/// Most records of any state. Past it, the oldest decided records go
/// first; a waiting or active one is never dropped to make room.
pub const MAX_ENTRIES: usize = 256;
/// Events per minute taken about one watched device, so a buggy watcher
/// can't flood one subject. One batch with more than this about one subject
/// can never be taken and is refused for good (400); a watcher splits its
/// sends to stay under it.
pub const SUBJECT_EVENTS_PER_MIN: u32 = 60;
/// Grant requests taken per watcher in any 60 seconds; more get 429.
pub const REQUESTS_PER_MIN: u32 = 6;

/// Where a grant stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantState {
    /// Asked for, not yet accepted: it widens nothing.
    Waiting,
    /// Flynn accepted it: the watcher may report about its subjects.
    Active,
    /// Flynn turned it away.
    Refused,
    /// A newer grant for the same watcher was accepted (or asked for, while
    /// this one was still waiting).
    Replaced,
    /// Flynn ended it.
    Revoked,
    /// The watcher's key was replaced or revoked.
    Ended,
}

impl GrantState {
    pub fn as_str(self) -> &'static str {
        match self {
            GrantState::Waiting => "waiting",
            GrantState::Active => "active",
            GrantState::Refused => "refused",
            GrantState::Replaced => "replaced",
            GrantState::Revoked => "revoked",
            GrantState::Ended => "ended",
        }
    }

    fn decided(self) -> bool {
        !matches!(self, GrantState::Waiting | GrantState::Active)
    }
}

/// One grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantRecord {
    /// The request as checked, subjects and scopes sorted.
    pub grant: Grant,
    /// The short fingerprint Flynn names on accept ([`grant_fingerprint`]).
    pub fingerprint: String,
    /// The watcher's key, 64 hex: the grant is bound to it.
    pub key: String,
    /// That key's short fingerprint ([`crate::batch::key_fingerprint`]).
    pub key_fingerprint: String,
    /// When that key was enrolled for the watcher, as it stood when the
    /// grant was asked for. Accepting the key again changes it. A record
    /// from before this field has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_since_ms: Option<i64>,
    pub state: GrantState,
    pub first_seen_ms: i64,
    pub last_seen_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decided_ms: Option<i64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct File {
    v: u32,
    entries: Vec<GrantRecord>,
}

impl GrantRecord {
    /// Does this record belong to the enrolment of its key that began at
    /// `since`? A record without the time (an older file) does when it was
    /// decided (active) or first asked for (waiting) no earlier than that.
    fn is_of(&self, since: i64) -> bool {
        match self.key_since_ms {
            Some(t) => t == since,
            None => {
                let made = match self.state {
                    GrantState::Active => self.decided_ms.unwrap_or(self.first_seen_ms),
                    _ => self.first_seen_ms,
                };
                made >= since
            }
        }
    }
}

/// What a request did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Requested {
    /// Recorded as waiting now (a new log line for Flynn).
    New(String),
    /// The same request is already waiting.
    StillWaiting(String),
    /// The same grant is already active.
    Active(String),
}

/// The fingerprint of a grant: the first 16 hex of SHA-256 over its own
/// domain, the watcher, the sorted subjects, the sorted scopes and the
/// watcher's key. `made_ms` is left out, so asking again is the same grant.
pub fn grant_fingerprint(g: &Grant, key_hex: &str) -> String {
    let mut subjects = g.subjects.clone();
    subjects.sort();
    let mut scopes = g.scopes.clone();
    scopes.sort();
    let text = format!(
        "kora-grant-fp/1\n{}\n{}\n{}\n{key_hex}",
        g.watcher,
        subjects.join(","),
        scopes.join(",")
    );
    let d = ring::digest::digest(&ring::digest::SHA256, text.as_bytes());
    hex(&d.as_ref()[..FINGERPRINT_LEN / 2])
}

/// Check an Ed25519 signature over [`kora_core::grant::GRANT_DOMAIN`] +
/// `body`.
pub fn verify(key: &[u8; 32], body: &[u8], signature: &[u8]) -> bool {
    let msg = kora_core::grant::signed_message(body);
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
        .verify(&msg, signature)
        .is_ok()
}

/// Sign a grant body as a watcher would (tests, and the Tentacle may use
/// it): the hex signature for the `Kora-Signature` header.
pub fn sign(pair: &ring::signature::Ed25519KeyPair, body: &[u8]) -> String {
    hex(pair.sign(&kora_core::grant::signed_message(body)).as_ref())
}

/// The grant registry, kept in memory and written through.
#[derive(Debug)]
pub struct Grants {
    path: PathBuf,
    entries: Vec<GrantRecord>,
}

impl Grants {
    /// Load `<dir>/grants.json` (missing: empty).
    pub fn load(dir: &Path) -> Result<Grants, String> {
        let path = dir.join("grants.json");
        let entries = match files::read_capped(&path, 4 << 20) {
            Ok(b) => {
                let f: File =
                    serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", path.display()))?;
                f.entries
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Ok(Grants { path, entries })
    }

    /// Write `entries`, then make them the registry. A failed write
    /// changes nothing in memory either: persistence fails closed (only
    /// [`Grants::end_where`] changes memory first).
    fn commit(&mut self, entries: Vec<GrantRecord>) -> Result<(), String> {
        let f = File { v: 1, entries };
        let bytes = serde_json::to_vec_pretty(&f).map_err(|e| e.to_string())?;
        files::write_atomic(&self.path, &bytes)
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        self.entries = f.entries;
        Ok(())
    }

    /// Every record.
    pub fn all(&self) -> &[GrantRecord] {
        &self.entries
    }

    /// The watcher's active grant, if any.
    pub fn active(&self, watcher: &str) -> Option<&GrantRecord> {
        self.entries
            .iter()
            .find(|r| r.state == GrantState::Active && r.grant.watcher == watcher)
    }

    /// The watcher whose active grant names `subject`, if any.
    pub fn watcher_of(&self, subject: &str) -> Option<&str> {
        self.entries
            .iter()
            .find(|r| r.state == GrantState::Active && r.grant.covers(subject))
            .map(|r| r.grant.watcher.as_str())
    }

    /// Record a checked request from `key` (enrolled for `grant.watcher`
    /// since `key_since_ms`; the caller checked that and the subjects). Asking again for a grant
    /// that is waiting or active changes nothing on disk.
    pub fn request(
        &mut self,
        grant: &Grant,
        key: &[u8; 32],
        key_since_ms: Option<i64>,
        now_ms: i64,
    ) -> Result<Requested, String> {
        let k = hex(key);
        let fp = grant_fingerprint(grant, &k);
        let watcher = grant.watcher.as_str();
        if let Some(r) = self
            .entries
            .iter_mut()
            .find(|r| r.grant.watcher == watcher && r.fingerprint == fp && !r.state.decided())
        {
            // memory only: a last-seen time is not worth a write
            r.last_seen_ms = r.last_seen_ms.max(now_ms);
            return Ok(if r.state == GrantState::Active {
                Requested::Active(fp)
            } else {
                Requested::StillWaiting(fp)
            });
        }
        let mut next = self.entries.clone();
        // one waiting request per watcher: the new one replaces it
        for r in next.iter_mut() {
            if r.grant.watcher == watcher && r.state == GrantState::Waiting {
                r.state = GrantState::Replaced;
                r.decided_ms = Some(now_ms);
            }
        }
        if next.len() >= MAX_ENTRIES {
            // the oldest decided record goes; a waiting or active one never
            let oldest = next
                .iter()
                .enumerate()
                .filter(|(_, r)| r.state.decided())
                .min_by_key(|(_, r)| r.decided_ms.unwrap_or(r.last_seen_ms))
                .map(|(i, _)| i);
            match oldest {
                Some(i) => {
                    next.remove(i);
                }
                None => return Err("the grant list is full".into()),
            }
        }
        let mut g = grant.clone();
        g.subjects.sort();
        g.scopes.sort();
        next.push(GrantRecord {
            grant: g,
            fingerprint: fp.clone(),
            key: k,
            key_fingerprint: crate::batch::key_fingerprint(key),
            key_since_ms,
            state: GrantState::Waiting,
            first_seen_ms: now_ms,
            last_seen_ms: now_ms,
            decided_ms: None,
        });
        self.commit(next)?;
        Ok(Requested::New(fp))
    }

    /// The record of `watcher` in state `want` whose fingerprint is exactly
    /// `fingerprint` (all [`FINGERPRINT_LEN`] hex: an owner decision names
    /// the whole thing, never a prefix).
    fn pick(&self, watcher: &str, fingerprint: &str, want: GrantState) -> Result<usize, String> {
        let fp = fingerprint.trim().to_ascii_lowercase();
        if fp.len() != FINGERPRINT_LEN || !fp.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!(
                "name the grant by its whole fingerprint ({FINGERPRINT_LEN} hex, from `owner kora grants`)"
            ));
        }
        self.entries
            .iter()
            .position(|r| r.grant.watcher == watcher && r.state == want && r.fingerprint == fp)
            .ok_or_else(|| {
                format!(
                    "no {} watcher grant for {watcher} has the fingerprint {fp}",
                    want.as_str()
                )
            })
    }

    /// The waiting grant an accept would take (the caller re-checks its
    /// subjects and key before [`Grants::accept`]).
    pub fn waiting(&self, watcher: &str, fingerprint: &str) -> Result<&GrantRecord, String> {
        self.pick(watcher, fingerprint, GrantState::Waiting)
            .map(|i| &self.entries[i])
    }

    /// Flynn accepts a waiting grant; the watcher's active one, if any, is
    /// replaced. Returns the record as accepted.
    pub fn accept(
        &mut self,
        watcher: &str,
        fingerprint: &str,
        now_ms: i64,
    ) -> Result<GrantRecord, String> {
        let i = self.pick(watcher, fingerprint, GrantState::Waiting)?;
        let mut next = self.entries.clone();
        for r in next.iter_mut() {
            if r.grant.watcher == watcher && r.state == GrantState::Active {
                r.state = GrantState::Replaced;
                r.decided_ms = Some(now_ms);
            }
        }
        next[i].state = GrantState::Active;
        next[i].decided_ms = Some(now_ms);
        let rec = next[i].clone();
        self.commit(next)?;
        Ok(rec)
    }

    /// Flynn turns a waiting grant away.
    pub fn refuse(
        &mut self,
        watcher: &str,
        fingerprint: &str,
        now_ms: i64,
    ) -> Result<GrantRecord, String> {
        let i = self.pick(watcher, fingerprint, GrantState::Waiting)?;
        let mut next = self.entries.clone();
        next[i].state = GrantState::Refused;
        next[i].decided_ms = Some(now_ms);
        let rec = next[i].clone();
        self.commit(next)?;
        Ok(rec)
    }

    /// Flynn ends a watcher's active grant.
    pub fn revoke(&mut self, watcher: &str, now_ms: i64) -> Result<GrantRecord, String> {
        let i = self
            .entries
            .iter()
            .position(|r| r.grant.watcher == watcher && r.state == GrantState::Active)
            .ok_or_else(|| format!("{watcher} has no active watcher grant"))?;
        let mut next = self.entries.clone();
        next[i].state = GrantState::Revoked;
        next[i].decided_ms = Some(now_ms);
        let rec = next[i].clone();
        self.commit(next)?;
        Ok(rec)
    }

    /// The watcher's key was replaced or revoked: its waiting and active
    /// grants end. Returns how many ended. They end in memory even when the
    /// write fails (an error then).
    pub fn end_for_watcher(&mut self, watcher: &str, now_ms: i64) -> Result<usize, String> {
        self.end_where(now_ms, |r| r.grant.watcher == watcher)
    }

    /// End every waiting or active grant that no longer belongs to an
    /// enrolled key (run on load: an ending whose write failed is still on
    /// disk). `enrolled_since` is when the record's key was enrolled for its
    /// watcher, `None` when it is not the enrolled key now. As
    /// [`Grants::end_for_watcher`] on a failed write.
    pub fn end_stale(
        &mut self,
        enrolled_since: impl Fn(&str, &str) -> Option<i64>,
        now_ms: i64,
    ) -> Result<usize, String> {
        self.end_where(now_ms, |r| {
            !enrolled_since(&r.grant.watcher, &r.key).is_some_and(|since| r.is_of(since))
        })
    }

    /// End the undecided records `ends` picks: in memory first, so a failed
    /// write leaves nothing honoured; the next write that works records it.
    fn end_where(
        &mut self,
        now_ms: i64,
        ends: impl Fn(&GrantRecord) -> bool,
    ) -> Result<usize, String> {
        let mut n = 0;
        for r in self.entries.iter_mut() {
            if !r.state.decided() && ends(r) {
                r.state = GrantState::Ended;
                r.decided_ms = Some(now_ms);
                n += 1;
            }
        }
        if n > 0 {
            self.commit(self.entries.clone())?;
        }
        Ok(n)
    }
}
