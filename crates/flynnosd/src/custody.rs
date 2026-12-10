//! Signed custody checkpoints (orientation Stage 9, FT-201).
//!
//! The service writes a C2SP checkpoint ([`crate::tlog`]) of the DISC chain
//! every `[custody] checkpoint_every` records and at least once a day, and
//! `flynnosd verify` checks every stored one against the chain
//! ([`CheckpointWitness`]).
//!
//! - **Tree.** The leaves are the chain's record hashes in `seq` order (every
//!   record, seals included), so the tree size is the record count and the
//!   RFC 6962 root commits to the whole history up to it.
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
//!
//! Honest limit: whoever has root on the box can rewrite the chain, the files
//! and re-sign with the key. These checkpoints catch a bug, a bad restore or
//! an agent that edits the store; copies root cannot reach (FT-203) catch
//! the rest.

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
use std::io::Write as _;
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
/// How often the writer looks at the head.
pub const TICK: Duration = Duration::from_secs(10);
/// The format the skills digest is taken over.
pub const SKILLS_FORMAT: &str = "flynnos-skills/1";
/// Default `[custody] origin`.
pub const DEFAULT_ORIGIN: &str = "flynnos/disc";
/// Default `[custody] checkpoint_every`.
pub const DEFAULT_EVERY: u32 = 1000;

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

/// A checkpoint ready to sign (built under the ledger lock, signed and
/// written outside it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pending {
    pub cp: Checkpoint,
    pub why: Due,
}

/// The service side: follows the chain, decides, signs and writes.
pub struct Writer {
    dir: PathBuf,
    origin: String,
    every: u64,
    key: Arc<CardKey>,
    tree: Tree,
    last: Option<Last>,
    /// Set when the chain no longer extends the last checkpoint: nothing is
    /// signed again until a person looks.
    halted: Option<String>,
}

impl Writer {
    /// Open `<data>/checkpoints` (created if missing) and read the newest
    /// checkpoint already there.
    pub fn open(
        data: &Path,
        origin: &str,
        every: u32,
        key: Arc<CardKey>,
    ) -> Result<Writer, String> {
        if !valid_origin(origin) {
            return Err(format!("{origin:?} cannot be a checkpoint origin"));
        }
        let d = dir(data);
        fs::create_dir_all(&d).map_err(|e| format!("cannot create {}: {e}", d.display()))?;
        let mut last: Option<Last> = None;
        for (name, text) in stored(&d)? {
            match own_checkpoint(&text) {
                Some((cp, ext)) => {
                    let l = Last {
                        size: cp.size,
                        time: ext.time_ms,
                        root: cp.root,
                    };
                    if last.is_none_or(|o| (l.size, l.time) > (o.size, o.time)) {
                        last = Some(l);
                    }
                }
                None => logging::warn(
                    "a stored checkpoint does not read; it is left alone",
                    &[("file", &name)],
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
            halted: None,
        })
    }

    /// Follow the chain to its head and say whether a checkpoint is due.
    /// `skills` is only called when one is. An error means signing has
    /// stopped (it repeats on every call).
    pub fn observe(
        &mut self,
        state: &State,
        now: i64,
        skills: impl FnOnce() -> String,
    ) -> Result<Option<Pending>, String> {
        if let Some(why) = &self.halted {
            return Err(why.clone());
        }
        let len = state.len() as u64;
        if let Some(l) = self.last
            && len < l.size
        {
            return Err(self.halt(format!(
                "the chain has {len} records but the last checkpoint covers {}: not signing (history cut short?)",
                l.size
            )));
        }
        while self.tree.size() < len {
            let h = state
                .hash_of(self.tree.size())
                .ok_or("the chain has a gap")?;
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
        let Some(why) = due(self.last.map(|l| (l.size, l.time)), len, now, self.every) else {
            return Ok(None);
        };
        let head = state.head().ok_or("the chain has no head")?;
        let ext = Ext {
            time_ms: now,
            head_seq: head.seq,
            head: head.h,
            skills: skills(),
        };
        Ok(Some(Pending {
            cp: Checkpoint {
                origin: self.origin.clone(),
                size: len,
                root: self.tree.root(),
                ext: ext.lines(),
            },
            why,
        }))
    }

    fn halt(&mut self, why: String) -> String {
        self.halted = Some(why.clone());
        why
    }

    /// Sign and store `p`; returns the file written.
    pub fn write(&mut self, p: &Pending) -> Result<PathBuf, String> {
        let note = p.cp.sign(&self.key)?;
        let ext = Ext::parse(&p.cp.ext).ok_or("the extension lines do not read")?;
        self.ensure_vkey()?;
        let path = self
            .dir
            .join(format!("{:016}-{}.{EXT}", p.cp.size, ext.time_ms.max(0)));
        crate::sextant::write_atomic(&path, note.as_bytes(), 0o644)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        crate::sextant::write_atomic(&self.dir.join(LATEST), note.as_bytes(), 0o644)
            .map_err(|e| format!("cannot write {}: {e}", self.dir.join(LATEST).display()))?;
        self.last = Some(Last {
            size: p.cp.size,
            time: ext.time_ms,
            root: p.cp.root,
        });
        Ok(path)
    }

    /// Add this key's vkey to `vkeys` unless it is there.
    fn ensure_vkey(&self) -> Result<(), String> {
        let line = Vkey::ed25519(&self.origin, self.key.public_key()).render();
        let path = self.dir.join(VKEYS);
        let have = fs::read_to_string(&path).unwrap_or_default();
        if have.lines().any(|l| l == line) {
            return Ok(());
        }
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let sep = if have.is_empty() || have.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        f.write_all(format!("{sep}{line}\n").as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| format!("cannot write {}: {e}", path.display()))
    }
}

/// A checkpoint this service wrote, read back without checking the
/// signature (the writer only needs its size, time and root).
fn own_checkpoint(text: &str) -> Option<(Checkpoint, Ext)> {
    let n = tlog::Note::parse(text).ok()?;
    let cp = Checkpoint::parse_body(&n.text).ok()?;
    let ext = Ext::parse(&cp.ext)?;
    Some((cp, ext))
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
            loop {
                let now = logging::now_ms();
                let r = reader.read_chain(|v, s| w.observe(s, now, || skills_digest(v)));
                match r {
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
                if shutdown.sleep(TICK) {
                    break;
                }
            }
        })
}

// ---------------------------------------------------------------- the witness

/// The stored checkpoints as a `verify` witness. Every checkpoint file must
/// be signed by a key in `vkeys` named after its origin, and agree with the
/// chain: its size no larger than the chain, its root the chain's root at
/// that size, its head line the chain's record at that seq. The newest one
/// is the head the witness reports.
pub struct CheckpointWitness {
    found: Result<Found, String>,
}

#[derive(Default)]
struct Found {
    /// `(file, checkpoint, extension)` of every file that read and verified.
    good: Vec<(String, Checkpoint, Ext)>,
    problems: Vec<String>,
}

impl CheckpointWitness {
    pub fn open(data: &Path) -> CheckpointWitness {
        CheckpointWitness {
            found: load(&dir(data)),
        }
    }
}

fn load(d: &Path) -> Result<Found, String> {
    let files = stored(d)?;
    let mut f = Found::default();
    if files.is_empty() {
        return Ok(f);
    }
    let mut keys = Vec::new();
    match fs::read_to_string(d.join(VKEYS)) {
        Ok(text) => {
            for line in text.lines().filter(|l| !l.is_empty()) {
                match Vkey::parse(line) {
                    Ok(k) => keys.push(k),
                    Err(e) => f.problems.push(format!("{VKEYS}: {e}")),
                }
            }
        }
        Err(e) => f.problems.push(format!("{VKEYS} cannot be read: {e}")),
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
                t_src: 1_000 + i64::from(sver),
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
        Writer::open(dir, "synthetic.example/disc", every, key()).unwrap()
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
        let r = verify(&dir, &crate::verify::witnesses(&dir));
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
        let r = verify(&dir, &crate::verify::witnesses(&dir));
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
        let text = verify(&dir, &crate::verify::witnesses(&dir)).render();
        assert!(text.contains("cut short"), "{text}");
        let e = writer(&dir, 1)
            .observe(&short, 2, || SKILLS.into())
            .unwrap_err();
        assert!(e.contains("cut short"), "{e}");

        // back to the full chain: fine again
        fs::remove_file(store_path(&dir)).unwrap();
        grow(&dir, 3, "a");
        assert!(verify(&dir, &crate::verify::witnesses(&dir)).ok());

        // a changed byte in a stored checkpoint breaks its signature
        let d = super::dir(&dir);
        let (name, body) = stored(&d).unwrap().remove(0);
        let forged = body.replace("\ntime 1\n", "\ntime 5\n");
        assert_ne!(forged, body);
        fs::write(d.join(&name), &forged).unwrap();
        let text = verify(&dir, &crate::verify::witnesses(&dir)).render();
        assert!(text.contains("does not verify"), "{text}");

        // the right text, but its key is not in vkeys
        fs::write(d.join(&name), &body).unwrap();
        fs::write(d.join(VKEYS), "").unwrap();
        let text = verify(&dir, &crate::verify::witnesses(&dir)).render();
        assert!(text.contains("no signature by a known key"), "{text}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_checkpoints_is_not_a_failure() {
        let dir = tmpdir("custody-none");
        grow(&dir, 2, "a");
        let r = verify(&dir, &crate::verify::witnesses(&dir));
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
        assert!(Writer::open(&dir, "flynnos-card/1", 1, key()).is_err());
        assert!(Writer::open(&dir, "has space", 1, key()).is_err());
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
