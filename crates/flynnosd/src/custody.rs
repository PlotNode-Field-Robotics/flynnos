//! Signed custody checkpoints (orientation Stage 9, FT-201).
//!
//! The service writes a C2SP checkpoint ([`crate::tlog`]) of the DISC chain
//! every `[custody] checkpoint_every` records and at least once a day, and
//! `flynnosd verify` checks every stored one against the chain
//! ([`CheckpointWitness`]).
//!
//! - **Tree.** One leaf per record in `seq` order (every record, seals
//!   included), so the tree size is the record count and the RFC 6962 root
//!   commits to the whole history up to it. A leaf's data is the record's
//!   chain hash as its raw 32 bytes (not hex), so the leaf hash is
//!   `SHA-256(0x00 || h)`. The writer copies at most [`MAX_LEAVES`] hashes
//!   per look while holding the ledger lock and hashes them after letting it
//!   go, so catching up on a long chain never stalls the service.
//! - **Extension lines** (signed with the rest of the note text): `time <unix
//!   ms>`, `head <seq> <hex chain hash>` (the newest record covered, as
//!   `verify` prints it) and `skills sha256:<hex>`, the digest of the skills
//!   manifest in force: every procedure the owner confirmed and that is
//!   served now, as name, version and manifest digest ([`skills_digest`]).
//!   So "which safety procedures were in force at record N" has a signed
//!   answer.
//! - **Key.** The card's Ed25519 key (`[sextant] card_key`, made by
//!   `flynnosd sextant keygen`): no second key to make, store or rotate. The
//!   signed-note key name is the origin. A note signature can never pass for
//!   a card signature: the card signs bytes that start with its own domain
//!   prefix, which an origin may not start with, and the key refuses to
//!   sign a note that does. With no card key, no checkpoint is written.
//!   `verify` trusts a line of `vkeys` only when its public key is the
//!   configured card key (read from the secrets store, public half kept) or
//!   one `flynnosd sextant keygen --rotate` retired into the secrets store
//!   (`<card_key>-retired`): never `vkeys` or the data dir's
//!   `card-keys.json`, which sit beside the files they vouch for. The writer
//!   likewise reads back only the stored checkpoints its own key signed.
//! - **Files, not ledger records.** One file per checkpoint under
//!   `<data>/checkpoints/` (`<size>-<time>.ckpt`, the size zero-padded so
//!   names sort), a copy of the newest as `checkpoint`, and `vkeys` (the
//!   verifier key of every key that ever signed one, one per line). A record
//!   in the chain cannot attest to the chain it is part of (it would add to
//!   the size it states, and the every-N count would feed itself), and a new
//!   record type needs a decision (RL-30). Plain files in the spec's own text
//!   format are what the outside witnesses (FT-203: USB, the public repo,
//!   OpenTimestamps) copy as they are, and `verify` reads them without the
//!   ledger. They are small (a few hundred bytes) and kept.
//! - **Never inconsistent.** A log must never sign a checkpoint that does not
//!   extend the last one it signed (tlog-checkpoint). Before signing, the
//!   writer recomputes the root at the last checkpoint's size from the chain
//!   it has now; if that differs, or the chain is shorter (a bad restore, a
//!   rewrite), it stops signing and says why, and `verify` fails.
//! - **Missing is a failure.** The writer signs the first checkpoint seconds
//!   after the chain has a record, so with a card key in the secrets store
//!   and a chain whose first record is over a day old there must be one:
//!   `verify` fails when there is none. It also fails when `checkpoint` or
//!   `vkeys` is there without a stored checkpoint, when `checkpoint` is not a
//!   copy of a stored one (the newest was deleted), and when records piled up
//!   for over two days after the newest one. The key and the record times
//!   are not in this folder, so deleting it does not remove them. With no
//!   card key ever made, holding no checkpoint is the normal state.
//!
//! Honest limit: that newer checkpoints existed is known only from the
//! `checkpoint` copy. Without any key, someone with file access can delete
//! the newest `.ckpt`, copy an older one over `checkpoint` and cut the chain
//! to match: `verify` and `export` then pass. The two-day rule only catches
//! records left uncovered, not records cut away. Deleting the card key as
//! well as this folder looks like a box that never had a key, and whoever
//! has root on the box can rewrite the chain, the files and re-sign with the
//! key. These checkpoints catch a bug, a bad restore or an agent that edits
//! the store; closing the rest needs an outside witness, a copy of the head
//! that person cannot reach (FT-203).

use crate::logging;
use crate::tlog::{self, Checkpoint, Tree, Vkey};
use crate::verify::{Witness, WitnessHead};
use disc::State;
use flynnos_items::canon;
use flynnos_items::model::View;
use flynnos_platform::Shutdown;
use flynnos_sextant::card::CardKey;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// The checkpoint directory inside the data dir.
pub const DIR: &str = "checkpoints";
/// The newest checkpoint, copied whole.
pub const LATEST: &str = "checkpoint";
/// The verifier keys, one vkey per line.
pub const VKEYS: &str = "vkeys";
/// The extension of one stored checkpoint.
pub const EXT: &str = "ckpt";
/// The longest gap between two checkpoints.
pub const DAY_MS: i64 = 86_400_000;
/// The longest stretch of records (first to newest) the newest checkpoint may
/// leave uncovered before `verify` calls it stale: twice the writer's gap.
pub const STALE_MS: i64 = 2 * DAY_MS;
/// How often the writer looks at the head.
pub const TICK: Duration = Duration::from_secs(10);
/// The format the skills digest is taken over.
pub const SKILLS_FORMAT: &str = "flynnos-skills/1";
/// Default `[custody] origin`.
pub const DEFAULT_ORIGIN: &str = "flynnos/disc";
/// Default `[custody] checkpoint_every`.
pub const DEFAULT_EVERY: u32 = 1000;
/// The most record hashes copied out under the ledger lock in one look.
pub const MAX_LEAVES: usize = 50_000;

pub fn dir(data: &Path) -> PathBuf {
    data.join(DIR)
}

/// Whether `s` may be the origin (and so the key name): a signed-note key
/// name that cannot start like the card's signed bytes.
pub fn valid_origin(s: &str) -> bool {
    tlog::valid_name(s) && !s.starts_with("flynnos-card")
}

/// The digest of the skills manifest in force: `sha256:` and the SHA-256 of
/// the canonical JSON (RFC 8785) of `{format, skills}`, where `skills` is
/// every procedure served now (live and owner-confirmed, checked as `get
/// @skill/<name>` checks it), sorted by name, each `{name, version,
/// digest}`. No procedure gives the digest of an empty list.
pub fn skills_digest(view: &View) -> String {
    use flynnos_records::{kinds::PROCEDURE, procedure};
    let names: BTreeSet<&str> = view
        .items
        .values()
        .filter(|it| it.kind == PROCEDURE && !it.voided)
        .filter_map(|it| it.fields.get("name").and_then(Value::as_str))
        .collect();
    let skills: Vec<Value> = names
        .into_iter()
        .filter_map(|n| procedure::current(view, n))
        .map(|s| json!({"name": s.name, "version": s.version, "digest": s.digest}))
        .collect();
    format!(
        "sha256:{}",
        canon::hash_value(&json!({"format": SKILLS_FORMAT, "skills": skills}))
    )
}

/// What the extension lines say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ext {
    pub time_ms: i64,
    pub head_seq: u64,
    pub head: [u8; 32],
    pub skills: String,
}

impl Ext {
    pub fn lines(&self) -> Vec<String> {
        vec![
            format!("time {}", self.time_ms),
            format!("head {} {}", self.head_seq, tlog::hex(&self.head)),
            format!("skills {}", self.skills),
        ]
    }

    pub fn parse(lines: &[String]) -> Option<Ext> {
        let get = |k: &str| {
            lines
                .iter()
                .find_map(|l| l.strip_prefix(k)?.strip_prefix(' '))
        };
        let time_ms = get("time")?.parse().ok()?;
        let (seq, h) = get("head")?.split_once(' ')?;
        let skills = get("skills")?;
        let skills_ok = skills
            .strip_prefix("sha256:")
            .is_some_and(|x| tlog::unhex::<32>(x).is_some());
        if !skills_ok {
            return None;
        }
        Some(Ext {
            time_ms,
            head_seq: seq.parse().ok()?,
            head: tlog::unhex::<32>(h)?,
            skills: skills.to_string(),
        })
    }
}

/// Why a checkpoint is due.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due {
    /// None was written yet.
    First,
    /// `checkpoint_every` records since the last one.
    Every,
    /// A day since the last one.
    Daily,
}

impl Due {
    pub fn as_str(self) -> &'static str {
        match self {
            Due::First => "first",
            Due::Every => "every",
            Due::Daily => "daily",
        }
    }
}

/// Whether a checkpoint is due for a chain of `size` records at `now`, after
/// the last one `(size, time)`. An empty chain never gets one.
pub fn due(last: Option<(u64, i64)>, size: u64, now: i64, every: u64) -> Option<Due> {
    if size == 0 {
        return None;
    }
    let Some((at, t)) = last else {
        return Some(Due::First);
    };
    if size >= at.saturating_add(every.max(1)) {
        Some(Due::Every)
    } else if now.saturating_sub(t) >= DAY_MS {
        Some(Due::Daily)
    } else {
        None
    }
}

/// The last checkpoint written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Last {
    size: u64,
    time: i64,
    root: [u8; 32],
}

/// A checkpoint ready to sign (signed and written outside the ledger lock).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub cp: Checkpoint,
    pub why: Due,
}

/// What one look under the ledger lock copies out: a run of record hashes
/// starting at `from`, the chain's length and head, and the skills digest
/// when a checkpoint will be due once the hashes are in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub from: u64,
    pub hashes: Vec<[u8; 32]>,
    pub len: u64,
    pub head: Option<(u64, [u8; 32])>,
    pub skills: Option<String>,
}

/// The service side: follows the chain, decides, signs and writes.
pub struct Writer {
    dir: PathBuf,
    origin: String,
    every: u64,
    key: Arc<CardKey>,
    tree: Tree,
    last: Option<Last>,
    /// The newest signed note while its `checkpoint` copy is still owed.
    uncopied: Option<String>,
    /// Set when the chain no longer extends the last checkpoint: nothing is
    /// signed again until a person looks.
    halted: Option<String>,
    /// The most hashes one [`Writer::snapshot`] copies ([`MAX_LEAVES`]).
    max_leaves: usize,
}

impl Writer {
    /// Open `<data>/checkpoints` (created if missing, never through a
    /// link) and read back the newest checkpoint already there that this
    /// key or a `retired` one (`pinned_keys`) signed, so a rotation does not
    /// drop the history check. A file none of them signed (forged, damaged,
    /// or by another key) is skipped with a warning: it can neither delay a checkpoint nor
    /// stop signing.
    pub fn open(
        data: &Path,
        origin: &str,
        every: u32,
        key: Arc<CardKey>,
        retired: &[[u8; 32]],
    ) -> Result<Writer, String> {
        if !valid_origin(origin) {
            return Err(format!("{origin:?} cannot be a checkpoint origin"));
        }
        let d = dir(data);
        fs::create_dir_all(&d).map_err(|e| format!("cannot create {}: {e}", d.display()))?;
        let meta =
            fs::symlink_metadata(&d).map_err(|e| format!("cannot read {}: {e}", d.display()))?;
        if !meta.is_dir() {
            return Err(format!("{} is not a plain directory", d.display()));
        }
        let mut last: Option<Last> = None;
        for (name, text) in stored(&d)? {
            let read = retired
                .iter()
                .fold(own_checkpoint(&text, key.public_key()), |r, k| {
                    r.or_else(|why| own_checkpoint(&text, k).map_err(|_| why))
                });
            match read {
                Ok((cp, ext)) => {
                    let l = Last {
                        size: cp.size,
                        time: ext.time_ms,
                        root: cp.root,
                    };
                    if last.is_none_or(|o| (l.size, l.time) > (o.size, o.time)) {
                        last = Some(l);
                    }
                }
                Err(why) => logging::warn(
                    "a stored checkpoint is not this key's; it is skipped",
                    &[("file", &name), ("reason", &why)],
                ),
            }
        }
        Ok(Writer {
            dir: d,
            origin: origin.to_string(),
            every: u64::from(every.max(1)),
            key,
            tree: Tree::new(),
            last,
            uncopied: None,
            halted: None,
            max_leaves: MAX_LEAVES,
        })
    }

    /// The part that runs under the ledger lock: copy out at most
    /// `max_leaves` record hashes the tree does not have yet, the length and
    /// head, and (only when a checkpoint will then be due) the skills
    /// digest. Cheap: no hashing here.
    pub fn snapshot(&self, state: &State, now: i64, skills: impl FnOnce() -> String) -> Snapshot {
        let len = state.len() as u64;
        let from = self.tree.size();
        let mut s = Snapshot {
            from,
            hashes: Vec::new(),
            len,
            head: state.head().map(|h| (h.seq, h.h)),
            skills: None,
        };
        if self.halted.is_some() || from > len {
            return s;
        }
        let upto = len.min(from.saturating_add(self.max_leaves as u64));
        s.hashes = (from..upto)
            .filter_map(|q| state.hash_of(q).copied())
            .collect();
        let caught_up = from + s.hashes.len() as u64 == len;
        if caught_up && due(self.last.map(|l| (l.size, l.time)), len, now, self.every).is_some() {
            s.skills = Some(skills());
        }
        s
    }

    /// The part that runs after the lock is let go: hash the copied leaves
    /// and say whether a checkpoint is due. `Ok(None)` while still catching
    /// up. An error means signing has stopped (it repeats on every call).
    pub fn advance(&mut self, s: Snapshot, now: i64) -> Result<Option<Pending>, String> {
        if let Some(why) = &self.halted {
            return Err(why.clone());
        }
        if let Some(l) = self.last
            && s.len < l.size
        {
            return Err(self.halt(format!(
                "the chain has {} records but the last checkpoint covers {}: not signing (history cut short?)",
                s.len, l.size
            )));
        }
        if s.len < self.tree.size() {
            return Err(self.halt(format!(
                "the chain has {} records but {} were already read: not signing (history cut short?)",
                s.len,
                self.tree.size()
            )));
        }
        if s.from != self.tree.size() {
            return Ok(None); // a stale copy: the next look starts at the right place
        }
        for h in &s.hashes {
            self.tree.push(h);
            if let Some(l) = self.last
                && self.tree.size() == l.size
                && self.tree.root() != l.root
            {
                return Err(self.halt(format!(
                    "the chain's root at size {} is not the last checkpoint's: not signing (history rewritten?)",
                    l.size
                )));
            }
        }
        if self.tree.size() < s.len {
            return Ok(None);
        }
        let Some(why) = due(self.last.map(|l| (l.size, l.time)), s.len, now, self.every) else {
            return Ok(None);
        };
        let (Some((head_seq, head)), Some(skills)) = (s.head, s.skills) else {
            return Ok(None);
        };
        let ext = Ext {
            time_ms: now,
            head_seq,
            head,
            skills,
        };
        Ok(Some(Pending {
            cp: Checkpoint {
                origin: self.origin.clone(),
                size: s.len,
                root: self.tree.root(),
                ext: ext.lines(),
            },
            why,
        }))
    }

    /// [`Writer::snapshot`] then [`Writer::advance`] in one go (tests, and
    /// any caller that is not holding a lock).
    pub fn observe(
        &mut self,
        state: &State,
        now: i64,
        skills: impl FnOnce() -> String,
    ) -> Result<Option<Pending>, String> {
        let s = self.snapshot(state, now, skills);
        self.advance(s, now)
    }

    fn halt(&mut self, why: String) -> String {
        self.halted = Some(why.clone());
        why
    }

    /// Sign and store `p`; returns the file written.
    pub fn write(&mut self, p: &Pending) -> Result<PathBuf, String> {
        let note = p.cp.sign(&self.key)?;
        let ext = Ext::parse(&p.cp.ext).ok_or("the extension lines do not read")?;
        // first: a `vkeys` that cannot be written must not leave a new
        // checkpoint file behind on every tick
        self.ensure_vkey()?;
        let path = self
            .dir
            .join(format!("{:016}-{}.{EXT}", p.cp.size, ext.time_ms.max(0)));
        crate::sextant::write_atomic(&path, note.as_bytes(), 0o644)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        // the checkpoint is stored: a failing copy below must not repeat it
        self.last = Some(Last {
            size: p.cp.size,
            time: ext.time_ms,
            root: p.cp.root,
        });
        self.uncopied = Some(note);
        self.retry_copy()?;
        Ok(path)
    }

    /// Write the `checkpoint` copy [`Writer::write`] still owes, from the note
    /// it already signed: no new `.ckpt` file. `Ok(true)` when it wrote one.
    pub fn retry_copy(&mut self) -> Result<bool, String> {
        let Some(note) = &self.uncopied else {
            return Ok(false);
        };
        let latest = self.dir.join(LATEST);
        crate::sextant::write_atomic(&latest, note.as_bytes(), 0o644)
            .map_err(|e| format!("cannot write {}: {e}", latest.display()))?;
        // the renames themselves must survive a power cut
        fs::File::open(&self.dir)
            .and_then(|d| d.sync_all())
            .map_err(|e| format!("cannot sync {}: {e}", self.dir.display()))?;
        self.uncopied = None;
        Ok(true)
    }

    /// Add this key's vkey to `vkeys` unless it is there. The file is
    /// replaced whole (temporary file, then rename), never written through a
    /// link: a `vkeys` that is not a plain file is an error.
    fn ensure_vkey(&self) -> Result<(), String> {
        let line = Vkey::ed25519(&self.origin, self.key.public_key()).render();
        let path = self.dir.join(VKEYS);
        let have = match fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() => fs::read_to_string(&path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?,
            Ok(_) => return Err(format!("{} is not a plain file", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        if have.lines().any(|l| l == line) {
            return Ok(());
        }
        let mut text = have;
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&line);
        text.push('\n');
        crate::sextant::write_atomic(&path, text.as_bytes(), 0o644)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))
    }
}

/// A stored checkpoint, read back only if `public_key` signed it (under the
/// checkpoint's own origin, so an origin change keeps the old ones).
fn own_checkpoint(text: &str, public_key: &[u8; 32]) -> Result<(Checkpoint, Ext), String> {
    let n = tlog::Note::parse(text)?;
    let body = Checkpoint::parse_body(&n.text)?;
    let cp = Checkpoint::open(text, &[Vkey::ed25519(&body.origin, public_key)])?;
    let ext = Ext::parse(&cp.ext).ok_or("no time, head or skills line")?;
    Ok((cp, ext))
}

/// Every `*.ckpt` file in `d` as `(file name, text)`, sorted by name. A
/// missing directory has none.
fn stored(d: &Path) -> Result<Vec<(String, String)>, String> {
    let entries = match fs::read_dir(d) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", d.display())),
    };
    let mut out = Vec::new();
    for e in entries {
        let e = e.map_err(|e| format!("cannot read {}: {e}", d.display()))?;
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.ends_with(&format!(".{EXT}")) || name.starts_with('.') {
            continue;
        }
        let meta =
            fs::symlink_metadata(e.path()).map_err(|err| format!("cannot read {name}: {err}"))?;
        if !meta.is_file() || meta.len() > tlog::MAX_NOTE as u64 {
            out.push((name, String::new()));
            continue;
        }
        let text = fs::read_to_string(e.path()).unwrap_or_default();
        out.push((name, text));
    }
    out.sort();
    Ok(out)
}

/// Run the writer until `shutdown`: one look at the head every [`TICK`].
pub fn spawn(
    reader: flynnos_items::store::ItemReader<disc_store_file::FileStore>,
    mut w: Writer,
    shutdown: Shutdown,
) -> std::io::Result<JoinHandle<()>> {
    std::thread::Builder::new()
        .name("custody".into())
        .spawn(move || {
            let mut said = String::new();
            let mut said_copy = String::new();
            loop {
                match w.retry_copy() {
                    Ok(true) => {
                        said_copy.clear();
                        logging::info("checkpoint copy written", &[]);
                    }
                    Err(e) if e != said_copy => {
                        logging::warn("checkpoint copy not written", &[("error", &e)]);
                        said_copy = e;
                    }
                    _ => {}
                }
                let now = logging::now_ms();
                // copy under the lock, hash after it is let go
                let snap = reader.read_chain(|v, s| w.snapshot(s, now, || skills_digest(v)));
                let more =
                    !snap.hashes.is_empty() && snap.from + (snap.hashes.len() as u64) < snap.len;
                match w.advance(snap, now) {
                    Ok(Some(p)) => match w.write(&p) {
                        Ok(path) => {
                            said.clear();
                            logging::info(
                                "checkpoint signed",
                                &[
                                    ("size", &p.cp.size.to_string()),
                                    ("why", p.why.as_str()),
                                    ("file", &path.display().to_string()),
                                ],
                            );
                        }
                        Err(e) if e != said => {
                            logging::warn("checkpoint not written", &[("error", &e)]);
                            said = e;
                        }
                        Err(_) => {}
                    },
                    Ok(None) => {}
                    Err(e) if e != said => {
                        logging::error("checkpoints stopped", &[("error", &e)]);
                        said = e;
                    }
                    Err(_) => {}
                }
                // still catching up: take the next run soon, not in a tick
                let pause = if more {
                    Duration::from_millis(50)
                } else {
                    TICK
                };
                if shutdown.sleep(pause) {
                    break;
                }
            }
        })
}

// ---------------------------------------------------------------- the witness

/// The stored checkpoints as a `verify` witness. Every checkpoint file must
/// be signed by a key in `vkeys` named after its origin whose public key is
/// pinned ([`pinned_keys`]: the configured card key or a replaced one), and
/// agree with the chain: its size no larger than the chain, its root the
/// chain's root at that size, its head line the chain's record at that seq.
/// The newest one is the head the witness reports.
pub struct CheckpointWitness {
    found: Result<Found, String>,
    /// The clock when it was opened, for how old an uncovered chain is.
    now_ms: i64,
}

#[derive(Default)]
struct Found {
    /// `(file, checkpoint, extension)` of every file that read and verified.
    good: Vec<(String, Checkpoint, Ext)>,
    problems: Vec<String>,
    /// No checkpoint file at all, though a card key is configured (now or
    /// before a rotation): fine only while the chain is new.
    none_but_keyed: bool,
}

impl CheckpointWitness {
    /// The witness for `data`, its keys pinned to the card key named
    /// `card_key` in the secrets store.
    pub fn open(data: &Path, card_key: &str) -> CheckpointWitness {
        CheckpointWitness::with_keys(data, pinned_keys(data, card_key), logging::now_ms())
    }

    /// The witness with the pinned public keys given (none when no card key
    /// is configured, an error when that cannot be told), at `now_ms`.
    pub fn with_keys(
        data: &Path,
        pinned: Result<Vec<[u8; 32]>, String>,
        now_ms: i64,
    ) -> CheckpointWitness {
        CheckpointWitness {
            found: load(&dir(data), &pinned),
            now_ms,
        }
    }
}

/// The public keys a checkpoint may be signed with: the card key named
/// `card_key` in the secrets store (only its public half is kept) and the
/// card keys `flynnosd sextant keygen --rotate` retired, also kept in the
/// secrets store ([`crate::sextant::retired_keys`]). Never `vkeys` or the
/// data dir's `card-keys.json`: those sit beside the files they would vouch
/// for. An empty list means no card key was ever made here; an error means
/// that cannot be told.
pub fn pinned_keys(data: &Path, card_key: &str) -> Result<Vec<[u8; 32]>, String> {
    use crate::sextant::{KeyLoad, load_key, retired_keys};
    let values = crate::devices::secret_paths(data).values;
    // `open` would create a missing store, and verify never writes; a link
    // in its place is not the store
    match fs::symlink_metadata(&values) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(format!("{} is not a plain directory", values.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("cannot read {}: {e}", values.display())),
    }
    let creds = flynnos_devices::secrets::SecretStore::open(values)
        .map_err(|e| format!("the secrets store cannot be opened: {e}"))?;
    let mut keys = match load_key(&creds, card_key) {
        KeyLoad::Loaded(k) => vec![*k.public_key()],
        KeyLoad::Missing => Vec::new(),
        KeyLoad::Bad(why) => return Err(format!("the card key cannot be used: {why}")),
    };
    for (_, p) in retired_keys(data, card_key)? {
        if let Some(k) = tlog::b64_decode(&p).and_then(|b| <[u8; 32]>::try_from(b).ok()) {
            keys.push(k);
        }
    }
    Ok(keys)
}

/// The text of the `checkpoint` copy, `None` when there is no such file. One
/// that is not a small plain file reads as empty, so it matches nothing.
fn read_latest(d: &Path) -> Result<Option<String>, String> {
    let path = d.join(LATEST);
    match fs::symlink_metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= tlog::MAX_NOTE as u64 => {
            Ok(Some(fs::read_to_string(&path).unwrap_or_default()))
        }
        Ok(_) => Ok(Some(String::new())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

fn load(d: &Path, pinned: &Result<Vec<[u8; 32]>, String>) -> Result<Found, String> {
    // before the files: the service writes the file first and the copy second,
    // so a copy read here has its file in the list below
    let latest = read_latest(d)?;
    let files = stored(d)?;
    let mut f = Found::default();
    if files.is_empty() {
        if latest.is_some() || fs::symlink_metadata(d.join(VKEYS)).is_ok() {
            f.problems.push(format!(
                "{DIR}/ has {LATEST} or {VKEYS} but no .{EXT} file (checkpoints deleted?)"
            ));
        } else {
            match pinned {
                Ok(keys) => f.none_but_keyed = !keys.is_empty(),
                Err(why) => f.problems.push(format!(
                    "there is no checkpoint, and whether one is due cannot be told: {why}"
                )),
            }
        }
        return Ok(f);
    }
    match &latest {
        None => f.problems.push(format!(
            "{LATEST}, the copy of the newest checkpoint, is missing (deleted?)"
        )),
        Some(text) if !files.iter().any(|(_, t)| t == text) => f.problems.push(format!(
            "{LATEST} is not a copy of any stored .{EXT} file (newest checkpoint deleted?)"
        )),
        Some(_) => {}
    }
    let mut keys = Vec::new();
    match pinned {
        Ok(p) if p.is_empty() => f
            .problems
            .push("the checkpoint key cannot be pinned: no card key is configured".into()),
        Err(why) => f
            .problems
            .push(format!("the checkpoint key cannot be pinned: {why}")),
        Ok(pinned) => match fs::read_to_string(d.join(VKEYS)) {
            Ok(text) => {
                for line in text.lines().filter(|l| !l.is_empty()) {
                    match Vkey::parse(line) {
                        Ok(k) if pinned.iter().any(|p| p.as_slice() == k.key) => keys.push(k),
                        Ok(k) => f.problems.push(format!(
                            "{VKEYS}: the key {}+{} is not the configured card key",
                            k.name,
                            tlog::hex(&k.id.to_be_bytes())
                        )),
                        Err(e) => f.problems.push(format!("{VKEYS}: {e}")),
                    }
                }
            }
            Err(e) => f.problems.push(format!("{VKEYS} cannot be read: {e}")),
        },
    }
    for (name, text) in files {
        let cp = match Checkpoint::open(&text, &keys) {
            Ok(cp) => cp,
            Err(e) => {
                f.problems.push(format!("{name}: {e}"));
                continue;
            }
        };
        let Some(ext) = Ext::parse(&cp.ext) else {
            f.problems
                .push(format!("{name}: no time, head or skills line"));
            continue;
        };
        if cp.size == 0 || ext.head_seq + 1 != cp.size {
            f.problems.push(format!(
                "{name}: head seq {} does not end a tree of size {}",
                ext.head_seq, cp.size
            ));
            continue;
        }
        f.good.push((name, cp, ext));
    }
    f.good.sort_by_key(|(_, cp, e)| (cp.size, e.time_ms));
    Ok(f)
}

impl Witness for CheckpointWitness {
    fn name(&self) -> String {
        "checkpoints".into()
    }

    fn latest(&self) -> Result<Option<WitnessHead>, String> {
        let f = self.found.as_ref().map_err(Clone::clone)?;
        Ok(f.good.last().map(|(_, _, e)| WitnessHead {
            seq: e.head_seq,
            hash: e.head,
        }))
    }

    fn audit(&self, state: &State) -> Vec<String> {
        let Ok(f) = &self.found else {
            return Vec::new(); // `latest` already says it cannot be read
        };
        let mut out = f.problems.clone();
        let len = state.len() as u64;
        let time_of = |seq: u64| state.record(seq).map(|r| r.header.t);
        if f.none_but_keyed
            && time_of(0).is_some_and(|first| self.now_ms.saturating_sub(first) > DAY_MS)
        {
            out.push(format!(
                "there is no checkpoint, but a card key is configured and the history of {len} records is over a day old (checkpoints deleted? if the key is new, restart the service: it signs one within seconds)"
            ));
        }
        if let Some((name, cp, _)) = f.good.last()
            && let (Some(first), Some(newest)) = (time_of(cp.size), time_of(len.saturating_sub(1)))
            && newest.saturating_sub(first) > STALE_MS
        {
            out.push(format!(
                "{name} is the newest checkpoint, but {} records over more than two days came after it (newer checkpoints deleted, or signing stopped?)",
                len - cp.size
            ));
        }
        let mut tree = Tree::new();
        for (name, cp, e) in &f.good {
            if cp.size > len {
                out.push(format!(
                    "{name}: covers {} records, the chain has only {len} (history cut short?)",
                    cp.size
                ));
                continue;
            }
            while tree.size() < cp.size {
                let Some(h) = state.hash_of(tree.size()) else {
                    break;
                };
                tree.push(h);
            }
            if tree.root() != cp.root {
                out.push(format!(
                    "{name}: its root at size {} is not the chain's (history rewritten?)",
                    cp.size
                ));
            } else if state.hash_of(e.head_seq) != Some(&e.head) {
                out.push(format!(
                    "{name}: its head line is not the chain's record {}",
                    e.head_seq
                ));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::store_path;
    use crate::store::testutil::tmpdir;
    use crate::verify::verify;
    use disc::{Ctx, Draft, append};
    use disc_sha256::Sha256Digest;
    use disc_store_file::{FileStore, Recovery, SyncPolicy};
    use flynnos_sextant::card::Seed;

    const SKILLS: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

    fn key() -> Arc<CardKey> {
        Arc::new(CardKey::from_seed(&Seed::from_bytes([0x42; 32])).unwrap())
    }

    /// Append `n` single-record batches of synthetic data (`tag` makes a
    /// different history) and return the state.
    fn grow(dir: &Path, n: u32, tag: &str) -> State {
        grow_at(dir, n, tag, 1_000)
    }

    /// `grow`, its records stamped from `t0` on.
    fn grow_at(dir: &Path, n: u32, tag: &str, t0: i64) -> State {
        fs::create_dir_all(dir).unwrap();
        let mut store =
            FileStore::open(&store_path(dir), SyncPolicy::Always, Recovery::Refuse).unwrap();
        let mut state = disc::load(&store, &Sha256Digest).unwrap();
        for _ in 0..n {
            let sver = u32::try_from(state.stream_seqs(7).len()).unwrap() + 1;
            let draft = Draft {
                kind: 1,
                sv: 1,
                stream: 7,
                sver,
                label: 1,
                credential: false,
                basis: None,
                payload: format!("synthetic {tag} {sver}").into_bytes(),
            };
            let ctx = Ctx {
                t_src: t0 + i64::from(sver),
                tsrc: 1,
                ceiling: 4,
                rules: [0; 32],
                steps: 1,
                signer: 0,
            };
            let next = append(&state, &[draft], &ctx, &Sha256Digest).unwrap();
            disc::persist(&mut store, &state, &next).unwrap();
            state = next;
        }
        state
    }

    fn writer(dir: &Path, every: u32) -> Writer {
        Writer::open(dir, "synthetic.example/disc", every, key(), &[]).unwrap()
    }

    /// One observe-and-write; returns why it wrote, if it did.
    fn step(w: &mut Writer, s: &State, now: i64) -> Option<Due> {
        let p = w.observe(s, now, || SKILLS.to_string()).unwrap()?;
        w.write(&p).unwrap();
        Some(p.why)
    }

    fn ckpt_files(dir: &Path) -> usize {
        stored(&super::dir(dir)).unwrap().len()
    }

    /// The witnesses, the checkpoint key pinned to the test key.
    fn ws(dir: &Path) -> Vec<Box<dyn Witness>> {
        vec![Box::new(CheckpointWitness::with_keys(
            dir,
            Ok(vec![*key().public_key()]),
            NOW,
        ))]
    }

    /// The clock `ws` checks at: seconds after `grow`'s first record.
    const NOW: i64 = 10_000;

    /// `ws` at another time.
    fn ws_at(dir: &Path, now: i64) -> Vec<Box<dyn Witness>> {
        let keys = Ok(vec![*key().public_key()]);
        vec![Box::new(CheckpointWitness::with_keys(dir, keys, now))]
    }

    #[test]
    fn deleting_the_checkpoint_folder_fails_verify_when_a_card_key_is_configured() {
        let dir = tmpdir("custody-deleted");
        let s = grow(&dir, 3, "a");
        card_key_in_store(&dir, None);
        let mut w = writer(&dir, 1000);
        step(&mut w, &s, 1).unwrap();
        let real = || crate::verify::witnesses(&dir, "sextant-card-key");
        assert!(
            verify(&dir, &real()).ok(),
            "{}",
            verify(&dir, &real()).render()
        );

        fs::remove_dir_all(super::dir(&dir)).unwrap();
        let r = verify(&dir, &real());
        assert_eq!(r.exit_code(), 1);
        let text = r.render();
        assert!(text.contains("witness checkpoints: FAILED"), "{text}");
        assert!(text.contains("there is no checkpoint, but"), "{text}");
        // the folder left in place but empty is the same
        fs::create_dir_all(super::dir(&dir)).unwrap();
        assert_eq!(verify(&dir, &real()).exit_code(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_first_run_without_a_checkpoint_passes_for_a_day_and_without_a_key_for_good() {
        let dir = tmpdir("custody-first-run");
        let s = grow(&dir, 2, "a");
        let first = s.record(0).unwrap().header.t;
        assert!(verify(&dir, &ws_at(&dir, first + DAY_MS)).ok());
        assert!(!verify(&dir, &ws_at(&dir, first + DAY_MS + 1)).ok());
        let keyless = |keys| -> Vec<Box<dyn Witness>> {
            vec![Box::new(CheckpointWitness::with_keys(&dir, keys, i64::MAX))]
        };
        assert!(verify(&dir, &keyless(Ok(Vec::new()))).ok());
        // a key store that cannot be read is not the same as no key
        let r = verify(&dir, &keyless(Err("synthetic".into())));
        assert_eq!(r.exit_code(), 1);
        assert!(r.render().contains("cannot be told"), "{}", r.render());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn deleting_only_the_newest_checkpoint_files_fails_verify() {
        let dir = tmpdir("custody-newest-gone");
        let s = grow(&dir, 2, "a");
        let mut w = writer(&dir, 1);
        step(&mut w, &s, 1).unwrap();
        let old_copy = fs::read(super::dir(&dir).join(LATEST)).unwrap();
        let s = grow(&dir, 2, "a");
        let p = w.observe(&s, 2, || SKILLS.into()).unwrap().unwrap();
        let newest = w.write(&p).unwrap();
        assert!(verify(&dir, &ws(&dir)).ok());

        // the copy still names the deleted one
        fs::remove_file(newest).unwrap();
        let text = verify(&dir, &ws(&dir)).render();
        assert!(text.contains("newest checkpoint deleted?"), "{text}");
        assert!(text.contains("result: FAILED"), "{text}");
        // a copy that lags one file (a crash between the two writes) is fine
        fs::write(super::dir(&dir).join(LATEST), old_copy).unwrap();
        assert!(verify(&dir, &ws(&dir)).ok());
        // no copy at all is not
        fs::remove_file(super::dir(&dir).join(LATEST)).unwrap();
        assert_eq!(verify(&dir, &ws(&dir)).exit_code(), 1);
        // nor is a folder with only its key list left
        fs::remove_file(super::dir(&dir).join(&stored(&super::dir(&dir)).unwrap()[0].0)).unwrap();
        let text = verify(&dir, &ws(&dir)).render();
        assert!(text.contains("checkpoints deleted?"), "{text}");
        assert!(text.contains("result: FAILED"), "{text}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn records_piling_up_for_days_after_the_newest_checkpoint_fail_verify() {
        let dir = tmpdir("custody-stale");
        let s = grow(&dir, 1, "a");
        let mut w = writer(&dir, 1000);
        step(&mut w, &s, 1).unwrap();
        // a long pause, then one new record: nothing piled up
        grow_at(&dir, 1, "a", 9 * DAY_MS);
        let r = verify(&dir, &ws(&dir));
        assert!(r.ok(), "{}", r.render());
        // records two days and more apart, none of them covered
        grow_at(&dir, 1, "a", 11 * DAY_MS + 1_000);
        let r = verify(&dir, &ws(&dir));
        assert_eq!(r.exit_code(), 1);
        assert!(r.render().contains("signing stopped?"), "{}", r.render());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A checkpoint signed by another synthetic key (what a forger without
    /// the card key can make), dropped into the checkpoint directory.
    fn plant_forged(dir: &Path, size: u64, time_ms: i64) {
        let other = CardKey::from_seed(&Seed::from_bytes([0x66; 32])).unwrap();
        plant_forged_with(dir, &other, size, time_ms);
    }

    fn plant_forged_with(dir: &Path, other: &CardKey, size: u64, time_ms: i64) {
        let cp = Checkpoint {
            origin: "synthetic.example/disc".into(),
            size,
            root: [7; 32],
            ext: Ext {
                time_ms,
                head_seq: size - 1,
                head: [8; 32],
                skills: SKILLS.into(),
            }
            .lines(),
        };
        let d = super::dir(dir);
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join(format!("{size:016}-{time_ms}.{EXT}")),
            cp.sign(other).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn a_forged_future_time_file_does_not_stop_the_daily_checkpoint() {
        let dir = tmpdir("custody-forged-time");
        let s = grow(&dir, 2, "a");
        let t0 = 1_796_800_000_000;
        let mut w = writer(&dir, 1000);
        assert_eq!(step(&mut w, &s, t0), Some(Due::First));
        // same size, a time far in the future, another key
        plant_forged(&dir, s.len() as u64, i64::MAX / 2);
        let mut w2 = writer(&dir, 1000);
        assert_eq!(step(&mut w2, &s, t0 + DAY_MS), Some(Due::Daily));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_forged_huge_size_file_does_not_halt_signing() {
        let dir = tmpdir("custody-forged-size");
        let s = grow(&dir, 2, "a");
        plant_forged(&dir, u64::MAX / 2, 1);
        let mut w = writer(&dir, 1000);
        assert_eq!(step(&mut w, &s, 10), Some(Due::First));
        let s = grow(&dir, 1, "a");
        let mut w2 = writer(&dir, 1);
        assert_eq!(step(&mut w2, &s, 20), Some(Due::Every));
        // verify still names the forged file: it is not the card key's
        let text = verify(&dir, &ws(&dir)).render();
        assert!(text.contains("no signature by a known key"), "{text}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_swapped_key_in_vkeys_fails_verify() {
        let dir = tmpdir("custody-swapped");
        let s = grow(&dir, 2, "a");
        // checkpoints made with another key, and that key put in vkeys:
        // vkeys agrees with them, but it is not the configured card key
        let other = Arc::new(CardKey::from_seed(&Seed::from_bytes([0x77; 32])).unwrap());
        let mut w = Writer::open(&dir, "synthetic.example/disc", 1000, other, &[]).unwrap();
        let p = w.observe(&s, 1, || SKILLS.into()).unwrap().unwrap();
        w.write(&p).unwrap();
        let r = verify(&dir, &ws(&dir));
        assert_eq!(r.exit_code(), 1);
        let text = r.render();
        assert!(text.contains("is not the configured card key"), "{text}");
        assert!(text.contains("no signature by a known key"), "{text}");
        // with no card key configured at all, nothing can be pinned
        let r = verify(&dir, &crate::verify::witnesses(&dir, "sextant-card-key"));
        assert_eq!(r.exit_code(), 1);
        assert!(r.render().contains("cannot be pinned"), "{}", r.render());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_long_chain_is_taken_in_runs() {
        let dir = tmpdir("custody-runs");
        let s = grow(&dir, 5, "a"); // 10 records
        let mut w = writer(&dir, 1000);
        w.max_leaves = 3;
        let mut looks = 0;
        let p = loop {
            looks += 1;
            let snap = w.snapshot(&s, 1, || SKILLS.into());
            assert!(snap.hashes.len() <= 3);
            if let Some(p) = w.advance(snap, 1).unwrap() {
                break p;
            }
            assert!(looks < 10);
        };
        assert_eq!(looks, 4);
        assert_eq!(p.cp.size, 10);
        // the same root as one pass over the whole chain
        let mut t = Tree::new();
        for q in 0..10 {
            t.push(s.hash_of(q).unwrap());
        }
        assert_eq!(p.cp.root, t.root());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_chain_cut_below_what_was_read_halts() {
        let dir = tmpdir("custody-shrink");
        let s = grow(&dir, 1, "a"); // 2 records
        let mut w = writer(&dir, 1000);
        assert_eq!(step(&mut w, &s, 1), Some(Due::First));
        let s = grow(&dir, 2, "a"); // 6 records read, no checkpoint due
        assert_eq!(step(&mut w, &s, 2), None);
        // the same history, cut back to 4: above the checkpoint, below what
        // the writer has read
        fs::remove_file(store_path(&dir)).unwrap();
        let short = grow(&dir, 2, "a");
        let e = w.observe(&short, 3, || SKILLS.into()).unwrap_err();
        assert!(e.contains("history cut short"), "{e}");
        // and it stays stopped, even once the chain is long again
        let s = grow(&dir, 5, "a");
        assert!(w.observe(&s, 4, || SKILLS.into()).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A secrets store holding the test card key (and `retired`, if any),
    /// as `flynnosd sextant keygen` leaves it.
    fn card_key_in_store(dir: &Path, retired: Option<&CardKey>) {
        let s =
            flynnos_devices::secrets::SecretStore::open(crate::devices::secret_paths(dir).values)
                .unwrap();
        s.add(
            "sextant-card-key",
            "key",
            &Seed::from_bytes([0x42; 32]).expose_b64(),
        )
        .unwrap();
        if let Some(r) = retired {
            s.add(
                "sextant-card-key-retired",
                "key",
                &format!("{} {}\n", r.kid(), r.public_key_b64()),
            )
            .unwrap();
        }
    }

    #[test]
    fn a_key_added_to_the_data_dir_list_does_not_make_a_forgery_verify() {
        let dir = tmpdir("custody-pin-file");
        let s = grow(&dir, 2, "a");
        card_key_in_store(&dir, None);
        let mut w = writer(&dir, 1000);
        assert_eq!(step(&mut w, &s, 1), Some(Due::First));
        let real = crate::verify::witnesses(&dir, "sextant-card-key");
        assert!(verify(&dir, &real).ok(), "{}", verify(&dir, &real).render());

        // a forger's key: signs a checkpoint, goes into vkeys and into the
        // data dir's card-keys.json as if keygen had retired it
        let forger = CardKey::from_seed(&Seed::from_bytes([0x99; 32])).unwrap();
        plant_forged_with(&dir, &forger, 4, 2);
        let d = super::dir(&dir);
        let mut vk = fs::read_to_string(d.join(VKEYS)).unwrap();
        vk.push_str(&Vkey::ed25519("synthetic.example/disc", forger.public_key()).render());
        vk.push('\n');
        fs::write(d.join(VKEYS), vk).unwrap();
        let sx = crate::sextant::dir(&dir);
        fs::create_dir_all(&sx).unwrap();
        fs::write(
            sx.join(crate::sextant::PREV_FILE),
            serde_json::json!({"prev": [{"kid": forger.kid(), "pubkey": forger.public_key_b64()}]})
                .to_string(),
        )
        .unwrap();

        let r = verify(&dir, &crate::verify::witnesses(&dir, "sextant-card-key"));
        assert_eq!(r.exit_code(), 1);
        let text = r.render();
        assert!(text.contains("is not the configured card key"), "{text}");
        assert!(text.contains("no signature by a known key"), "{text}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_key_retired_into_the_secrets_store_still_verifies() {
        let dir = tmpdir("custody-pin-retired");
        let s = grow(&dir, 2, "a");
        // checkpoints signed by an older card key, since rotated
        let old = Arc::new(CardKey::from_seed(&Seed::from_bytes([0x31; 32])).unwrap());
        let mut w =
            Writer::open(&dir, "synthetic.example/disc", 1000, Arc::clone(&old), &[]).unwrap();
        let p = w.observe(&s, 1, || SKILLS.into()).unwrap().unwrap();
        w.write(&p).unwrap();
        card_key_in_store(&dir, Some(&old));
        let r = verify(&dir, &crate::verify::witnesses(&dir, "sextant-card-key"));
        assert!(r.ok(), "{}", r.render());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn vkeys_is_never_written_through_a_link() {
        let dir = tmpdir("custody-link");
        let s = grow(&dir, 1, "a");
        let d = super::dir(&dir);
        fs::create_dir_all(&d).unwrap();
        let target = dir.join("elsewhere");
        fs::write(&target, "untouched\n").unwrap();
        std::os::unix::fs::symlink(&target, d.join(VKEYS)).unwrap();
        let mut w = writer(&dir, 1000);
        let p = w.observe(&s, 1, || SKILLS.into()).unwrap().unwrap();
        let e = w.write(&p).unwrap_err();
        assert!(e.contains("not a plain file"), "{e}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "untouched\n");
        fs::remove_dir_all(&dir).unwrap();
    }

    /// FT-1510: a failing copy does not add a checkpoint file every tick.
    #[test]
    fn a_failing_copy_does_not_repeat_the_checkpoint() {
        let dir = tmpdir("custody-copy-fails");
        let s = grow(&dir, 1, "a");
        // a folder where the `checkpoint` copy goes
        fs::create_dir_all(super::dir(&dir).join(LATEST)).unwrap();
        let mut w = writer(&dir, 1000);
        for now in [1, 10_001, 20_001] {
            if let Some(p) = w.observe(&s, now, || SKILLS.into()).unwrap() {
                w.write(&p).unwrap_err();
            }
        }
        assert_eq!(ckpt_files(&dir), 1);
        // FT-1779: once the copy can be written, it is, with no new file
        w.retry_copy().unwrap_err();
        fs::remove_dir(super::dir(&dir).join(LATEST)).unwrap();
        assert!(w.retry_copy().unwrap());
        assert!(!w.retry_copy().unwrap());
        assert_eq!(ckpt_files(&dir), 1);
        let copy = fs::read_to_string(super::dir(&dir).join(LATEST)).unwrap();
        let stored = stored(&super::dir(&dir)).unwrap();
        assert_eq!(copy, stored[0].1);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// FT-1510: after a key rotation the new key still will not sign a chain
    /// shorter than the last checkpoint of the old one.
    #[test]
    fn a_rotated_key_checks_the_old_checkpoints() {
        let dir = tmpdir("custody-rotated");
        let s = grow(&dir, 2, "a");
        let old = Arc::new(CardKey::from_seed(&Seed::from_bytes([0x31; 32])).unwrap());
        let origin = "synthetic.example/disc";
        let mut w = Writer::open(&dir, origin, 1000, Arc::clone(&old), &[]).unwrap();
        let p = w.observe(&s, 1, || SKILLS.into()).unwrap().unwrap();
        w.write(&p).unwrap();
        let retired = [*old.public_key()];
        let mut w = Writer::open(&dir, origin, 1000, key(), &retired).unwrap();
        let e = w
            .observe(&State::new(), DAY_MS * 2, || SKILLS.into())
            .unwrap_err();
        assert!(e.contains("not signing"), "{e}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_trigger_rules() {
        assert_eq!(due(None, 0, 0, 10), None);
        assert_eq!(due(None, 1, 0, 10), Some(Due::First));
        assert_eq!(due(Some((4, 0)), 13, 1, 10), None);
        assert_eq!(due(Some((4, 0)), 14, 1, 10), Some(Due::Every));
        assert_eq!(due(Some((4, 0)), 4, DAY_MS - 1, 10), None);
        assert_eq!(due(Some((4, 0)), 4, DAY_MS, 10), Some(Due::Daily));
    }

    #[test]
    fn every_n_records_writes_one() {
        let dir = tmpdir("custody-every");
        let s = grow(&dir, 1, "a"); // one record and its seal
        let mut w = writer(&dir, 6);
        assert_eq!(step(&mut w, &s, 1_000), Some(Due::First));
        // two more batches: 6 records, 4 new, not yet 6 new
        let s = grow(&dir, 2, "a");
        assert_eq!(step(&mut w, &s, 2_000), None);
        let s = grow(&dir, 1, "a"); // 8 records, 6 new
        assert_eq!(step(&mut w, &s, 3_000), Some(Due::Every));
        assert_eq!(step(&mut w, &s, 4_000), None);
        assert_eq!(ckpt_files(&dir), 2);
        // the newest copy and the vkey are there
        let latest = fs::read_to_string(super::dir(&dir).join(LATEST)).unwrap();
        assert!(
            latest.starts_with("synthetic.example/disc\n8\n"),
            "{latest}"
        );
        assert!(latest.contains("\nskills sha256:"), "{latest}");
        assert!(latest.contains("\nhead 7 "), "{latest}");
        let vk = fs::read_to_string(super::dir(&dir).join(VKEYS)).unwrap();
        assert_eq!(vk.lines().count(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_quiet_day_still_gets_one_on_the_injected_clock() {
        let dir = tmpdir("custody-daily");
        let s = grow(&dir, 2, "a");
        let t0 = 1_796_800_000_000;
        let mut w = writer(&dir, 1000);
        assert_eq!(step(&mut w, &s, t0), Some(Due::First));
        assert_eq!(step(&mut w, &s, t0 + DAY_MS - 1), None);
        assert_eq!(step(&mut w, &s, t0 + DAY_MS), Some(Due::Daily));
        assert_eq!(step(&mut w, &s, t0 + DAY_MS + 60_000), None);
        assert_eq!(ckpt_files(&dir), 2);
        // a restart reads the last one back and does not write again early
        let mut w2 = writer(&dir, 1000);
        assert_eq!(step(&mut w2, &s, t0 + DAY_MS + 120_000), None);
        assert_eq!(step(&mut w2, &s, t0 + 2 * DAY_MS), Some(Due::Daily));
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The real store file, whose appends fail on demand.
    struct Flaky {
        inner: FileStore,
        fail: Arc<std::sync::atomic::AtomicBool>,
    }

    impl disc::Store for Flaky {
        type Error = disc_store_file::StoreError;
        fn len(&self) -> Result<u64, Self::Error> {
            self.inner.len()
        }
        fn read(&self, seq: u64) -> Result<Option<Vec<u8>>, Self::Error> {
            self.inner.read(seq)
        }
        fn append_batch(&mut self, batch: &[Vec<u8>]) -> Result<(), Self::Error> {
            if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(disc_store_file::StoreError::Io("no space left".into()));
            }
            self.inner.append_batch(batch)
        }
        fn sync(&mut self) -> Result<(), Self::Error> {
            self.inner.sync()
        }
    }

    /// FT-1501: a write the disk refused is never signed. The daily
    /// checkpoint after it covers what is stored, and `verify` stays quiet.
    #[test]
    fn a_failed_write_is_not_in_the_next_checkpoint() {
        use flynnos_items::store::{CounterRng, ItemStore, ManualClock};
        let dir = tmpdir("custody-failed-write");
        fs::create_dir_all(&dir).unwrap();
        let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let store = Flaky {
            inner: FileStore::open(&store_path(&dir), SyncPolicy::Always, Recovery::Refuse)
                .unwrap(),
            fail: Arc::clone(&fail),
        };
        let (reader, items) = ItemStore::open_for_tests(
            store,
            Arc::new(flynnos_items::TestSchema::default()),
            Arc::new(ManualClock::new(1_000)),
            Arc::new(CounterRng::default()),
        )
        .unwrap();
        let add = || {
            let who = flynnos_items::Actor {
                agent: "a".into(),
                session: "s".into(),
            };
            let ops = serde_json::json!([{"op":"create","kind":"task",
                "fields":{"title":"t","description":"d"}}]);
            let p = items.plan(&who, None, &ops).unwrap();
            let stamp = flynnos_items::Stamp::AI_GUESS;
            items
                .commit(&who, &stamp, None, &p, serde_json::json!({}))
                .map(drop)
                .map_err(|f| f.unknown)
        };
        add().unwrap();
        let stored_len = reader.read_chain(|_, s| s.len() as u64);
        let t0 = 1_796_800_000_000;
        let mut w = writer(&dir, 1000);
        let look = |w: &mut Writer, now: i64| {
            reader
                .read_chain(|_, s| w.observe(s, now, || SKILLS.into()))
                .unwrap()
        };
        let p = look(&mut w, t0).unwrap();
        w.write(&p).unwrap();

        fail.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(add(), Err(true));
        let p = look(&mut w, t0 + DAY_MS).unwrap();
        assert_eq!((p.why, p.cp.size), (Due::Daily, stored_len));
        w.write(&p).unwrap();
        drop((reader, items));

        let r = verify(&dir, &ws(&dir));
        assert!(r.ok(), "{}", r.render());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stored_checkpoints_verify_against_the_chain() {
        let dir = tmpdir("custody-verify-ok");
        let s = grow(&dir, 2, "a");
        let mut w = writer(&dir, 2);
        step(&mut w, &s, 1).unwrap();
        let s = grow(&dir, 3, "a");
        step(&mut w, &s, 2).unwrap();
        let s = grow(&dir, 1, "a"); // the chain moved on past the newest
        drop(s);
        let r = verify(&dir, &ws(&dir));
        assert!(r.ok(), "{}", r.render());
        let text = r.render();
        assert!(
            text.contains("witness checkpoints: ok, agrees at seq 9 (2 behind)"),
            "{text}"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn verify_fails_on_a_rewritten_chain() {
        let dir = tmpdir("custody-rewritten");
        let s = grow(&dir, 3, "a");
        let mut w = writer(&dir, 1000);
        step(&mut w, &s, 1).unwrap();
        // the same length of history, written again with other contents
        fs::remove_file(store_path(&dir)).unwrap();
        let s2 = grow(&dir, 4, "b");
        let r = verify(&dir, &ws(&dir));
        assert_eq!(r.exit_code(), 1);
        let text = r.render();
        assert!(text.contains("witness checkpoints: FAILED"), "{text}");
        assert!(text.contains("history rewritten"), "{text}");
        // and the writer refuses to sign on top of it
        let mut w2 = writer(&dir, 1);
        let e = w2.observe(&s2, 2, || SKILLS.into()).unwrap_err();
        assert!(e.contains("history rewritten"), "{e}");
        assert!(w2.observe(&s2, 3, || SKILLS.into()).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn verify_fails_on_a_cut_chain_a_forged_file_or_an_unknown_key() {
        let dir = tmpdir("custody-cut");
        let s = grow(&dir, 3, "a");
        let mut w = writer(&dir, 1000);
        step(&mut w, &s, 1).unwrap();
        fs::remove_file(store_path(&dir)).unwrap();
        let short = grow(&dir, 1, "a");
        let text = verify(&dir, &ws(&dir)).render();
        assert!(text.contains("cut short"), "{text}");
        let e = writer(&dir, 1)
            .observe(&short, 2, || SKILLS.into())
            .unwrap_err();
        assert!(e.contains("cut short"), "{e}");

        // back to the full chain: fine again
        fs::remove_file(store_path(&dir)).unwrap();
        grow(&dir, 3, "a");
        assert!(verify(&dir, &ws(&dir)).ok());

        // a changed byte in a stored checkpoint breaks its signature
        let d = super::dir(&dir);
        let (name, body) = stored(&d).unwrap().remove(0);
        let forged = body.replace("\ntime 1\n", "\ntime 5\n");
        assert_ne!(forged, body);
        fs::write(d.join(&name), &forged).unwrap();
        let text = verify(&dir, &ws(&dir)).render();
        assert!(text.contains("does not verify"), "{text}");

        // the right text, but its key is not in vkeys
        fs::write(d.join(&name), &body).unwrap();
        fs::write(d.join(VKEYS), "").unwrap();
        let text = verify(&dir, &ws(&dir)).render();
        assert!(text.contains("no signature by a known key"), "{text}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_checkpoints_is_not_a_failure() {
        let dir = tmpdir("custody-none");
        grow(&dir, 2, "a");
        let r = verify(&dir, &ws(&dir));
        assert!(r.ok(), "{}", r.render());
        assert!(
            r.render()
                .contains("witness checkpoints: holds no head yet")
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_empty_chain_gets_none_and_origins_are_checked() {
        let dir = tmpdir("custody-empty");
        let mut w = writer(&dir, 1);
        assert_eq!(w.observe(&State::new(), 1, || SKILLS.into()), Ok(None));
        assert!(Writer::open(&dir, "flynnos-card/1", 1, key(), &[]).is_err());
        assert!(Writer::open(&dir, "has space", 1, key(), &[]).is_err());
        assert!(valid_origin(DEFAULT_ORIGIN));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn extension_lines_round_trip() {
        let e = Ext {
            time_ms: 1_796_800_000_000,
            head_seq: 41,
            head: [0xab; 32],
            skills: SKILLS.into(),
        };
        assert_eq!(Ext::parse(&e.lines()), Some(e));
        assert_eq!(Ext::parse(&["time 1".into()]), None);
    }
}
