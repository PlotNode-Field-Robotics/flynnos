//! `flynnosd verify`: the nightly custody check (orientation Stage 9, FT-202).
//!
//! Three questions, answered without writing anything:
//!
//! 1. **Chain.** Replay the whole DISC history from the store (`disc::load`,
//!    the same replay start-up uses; nothing is re-implemented here). Any
//!    record whose hash, link, order or format is off is named by `seq`.
//! 2. **Blobs.** Every `BlobRecorded` record in the chain names a hash; the
//!    bytes must be in `<data>/blobs`, be a plain file of the recorded size,
//!    and hash to the name. Read without taking the blob store's lock, so it
//!    runs beside the service. A forgotten hash (`BlobForgotten`) is the
//!    other way round: its bytes must be gone ("purge incomplete" if not).
//! 3. **Witnesses.** The chain head is compared with every witness's latest
//!    head, and a witness may check more against the whole chain
//!    ([`Witness::audit`]). The first is the signed checkpoints under
//!    `<data>/checkpoints` (FT-201, [`crate::custody::CheckpointWitness`]):
//!    every one must verify and agree with the chain, and having none where
//!    some are due is a failure (FT-1504). The seam is the
//!    [`Witness`] trait and [`witnesses`]: a new witness (FT-203) is a new
//!    impl added to the list, with no change to the rest.
//!
//! Exit codes: 0 everything checked agrees, 1 any mismatch or any check that
//! could not run. The report is a few plain lines.

use crate::commands::Ctx;
use crate::store::{STORE_FILE, store_path};
use disc::{State, StoreFault};
use disc_sha256::{Sha256, Sha256Digest};
use disc_store_file::{FileStore, StoreError};
use flynnos_blobs::{BlobId, BlobStore};
use flynnos_items::model::{Event, Payload, kinds};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

/// The newest head a witness holds: the record number and its chain hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WitnessHead {
    pub seq: u64,
    pub hash: [u8; 32],
}

/// Somewhere outside the ledger that remembers a head (OpenTimestamps,
/// checkpoint lines in the public repo, the phone, USB sticks). A witness may
/// be behind the chain, never ahead of it and never different at its `seq`.
pub trait Witness {
    /// Short name for the report.
    fn name(&self) -> String;
    /// The latest head it holds; `Ok(None)` when it holds none yet.
    fn latest(&self) -> Result<Option<WitnessHead>, String>;
    /// Anything else it finds wrong, checked against the whole replayed
    /// chain (for example every stored checkpoint, not only the newest).
    /// One line per problem; none by default.
    fn audit(&self, _state: &State) -> Vec<String> {
        Vec::new()
    }
}

/// The witnesses that exist today: the signed checkpoints (FT-201). FT-203
/// (the outside witness kinds) adds its own here.
/// `card_key` names the card key in the secrets store: the key every
/// checkpoint must be signed with.
pub fn witnesses(data_dir: &Path, card_key: &str) -> Vec<Box<dyn Witness>> {
    vec![Box::new(crate::custody::CheckpointWitness::open(
        data_dir, card_key,
    ))]
}

/// What one witness said about the head.
#[derive(Debug, PartialEq, Eq)]
pub enum WitnessOutcome {
    /// It holds no head yet.
    Empty,
    /// Its head is the chain's record at that seq; `behind` records newer.
    Agrees {
        seq: u64,
        behind: u64,
    },
    Problem(String),
}

/// The chain as far as it replayed: record count, head seq and head hash.
pub type ChainFacts = (u64, Option<u64>, Option<[u8; 32]>);

/// Everything `verify` found.
#[derive(Debug, Default)]
pub struct Report {
    /// Set when the chain replayed.
    pub chain: Option<ChainFacts>,
    /// `(referenced, checked ok)` when the blob check ran.
    pub blobs: Option<(usize, usize)>,
    pub witnesses: Vec<(String, WitnessOutcome)>,
    /// `sha256:<hex> (record seq n)` of every forgotten file: after a restore
    /// of an older export these are the ones to forget again.
    pub forgotten: Vec<String>,
    /// Every mismatch or check that could not run, one line each.
    pub problems: Vec<String>,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.problems.is_empty()
    }

    pub fn exit_code(&self) -> u8 {
        if self.ok() { 0 } else { 1 }
    }

    /// The plain-text report.
    pub fn render(&self) -> String {
        let mut o = String::new();
        match &self.chain {
            Some((n, Some(seq), Some(h))) => {
                let _ = writeln!(o, "chain: ok, {n} records, head seq {seq} hash {}", hex(h));
            }
            Some((n, _, _)) => {
                let _ = writeln!(o, "chain: ok, {n} records (empty)");
            }
            None => o.push_str("chain: FAILED\n"),
        }
        match self.blobs {
            Some((total, good)) if good == total => {
                let _ = writeln!(o, "blobs: ok, {total} referenced, all present and matching");
            }
            Some((total, good)) => {
                let _ = writeln!(o, "blobs: FAILED, {} of {total} bad", total - good);
            }
            None => o.push_str("blobs: not checked\n"),
        }
        if self.witnesses.is_empty() {
            o.push_str("witnesses: no witnesses yet\n");
        }
        for (name, w) in &self.witnesses {
            match w {
                WitnessOutcome::Empty => {
                    let _ = writeln!(o, "witness {name}: holds no head yet");
                }
                WitnessOutcome::Agrees { seq, behind: 0 } => {
                    let _ = writeln!(o, "witness {name}: ok, agrees at head seq {seq}");
                }
                WitnessOutcome::Agrees { seq, behind } => {
                    let _ = writeln!(
                        o,
                        "witness {name}: ok, agrees at seq {seq} ({behind} behind)"
                    );
                }
                WitnessOutcome::Problem(_) => {
                    let _ = writeln!(o, "witness {name}: FAILED");
                }
            }
        }
        for f in &self.forgotten {
            let _ = writeln!(o, "forgotten: {f}");
        }
        for p in &self.problems {
            let _ = writeln!(o, "problem: {p}");
        }
        let _ = writeln!(o, "result: {}", if self.ok() { "ok" } else { "FAILED" });
        o
    }
}

fn hex(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        let _ = write!(s, "{x:02x}");
    }
    s
}

/// Run all three checks on `data_dir`. Never writes.
pub fn verify(data_dir: &Path, witnesses: &[Box<dyn Witness>]) -> Report {
    let mut r = Report::default();
    let Some(state) = replay(data_dir, &mut r) else {
        return r;
    };
    let head = state.head();
    r.chain = Some((state.len() as u64, head.map(|h| h.seq), head.map(|h| h.h)));
    check_blobs(data_dir, &state, &mut r);
    check_witnesses(&state, witnesses, &mut r);
    r
}

/// The chain and its witnesses only, no blobs: what `export` asks before it
/// calls a copy good (FT-1508). Never writes.
pub fn verify_history(data_dir: &Path, witnesses: &[Box<dyn Witness>]) -> Report {
    let mut r = Report::default();
    if let Some(state) = replay(data_dir, &mut r) {
        let head = state.head();
        r.chain = Some((state.len() as u64, head.map(|h| h.seq), head.map(|h| h.h)));
        check_witnesses(&state, witnesses, &mut r);
    }
    r
}

/// Tries at reading the store when its end looks torn: the service may be
/// in the middle of appending a batch. Each try rescans from the start.
const SCAN_TRIES: u32 = 3;
const SCAN_PAUSE: Duration = Duration::from_millis(500);

/// Open the store read-only (never created, written, cut or synced: the
/// nightly unit has nothing writable) and replay the whole chain. A torn end
/// is retried a couple of times, since a live writer mid-append looks the
/// same; only a tail that stays torn is reported.
fn replay(data_dir: &Path, r: &mut Report) -> Option<State> {
    replay_with(data_dir, r, SCAN_PAUSE)
}

fn replay_with(data_dir: &Path, r: &mut Report, pause: Duration) -> Option<State> {
    let path = store_path(data_dir);
    if !path.is_file() {
        r.problems
            .push(format!("chain: no {STORE_FILE} in {}", data_dir.display()));
        return None;
    }
    let mut tries = 1;
    let store = loop {
        match FileStore::open_read_only(&path) {
            Ok(s) => break s,
            Err(StoreError::TornTail { .. }) if tries < SCAN_TRIES => {
                tries += 1;
                std::thread::sleep(pause);
            }
            Err(e) => {
                let again = if tries > 1 {
                    format!(" (still so after {tries} tries)")
                } else {
                    String::new()
                };
                r.problems
                    .push(format!("chain: cannot read the store: {e}{again}"));
                return None;
            }
        }
    };
    match disc::load(&store, &Sha256Digest) {
        Ok(s) => Some(s),
        Err(StoreFault::Verify(e)) => {
            r.problems.push(format!(
                "chain: record seq {} does not verify ({:?})",
                e.seq, e.kind
            ));
            None
        }
        Err(e) => {
            r.problems
                .push(format!("chain: the stored history is damaged ({e:?})"));
            None
        }
    }
}

/// The blobs the chain names (first record per hash wins, as in the read
/// model), as `hash -> (seq, recorded size)`.
fn referenced_blobs(state: &State, r: &mut Report) -> BTreeMap<String, (u64, u64)> {
    let mut out = BTreeMap::new();
    for &seq in state.seqs_of_kind(kinds::BLOB_RECORDED) {
        let payload = match state.payload(seq, &Sha256Digest) {
            Ok(payload) => payload,
            Err(e) => {
                r.problems.push(format!("blobs: {e}"));
                continue;
            }
        };
        match serde_json::from_slice::<Payload>(&payload) {
            Ok(Payload {
                ev: Event::BlobRecorded { hash, size, .. },
                ..
            }) => {
                out.entry(hash).or_insert((seq, size));
            }
            _ => r.problems.push(format!(
                "blobs: record seq {seq} is not a readable blob record"
            )),
        }
    }
    out
}

/// The forgotten hashes, as `hash -> seq` of the first record that says so.
fn forgotten_blobs(state: &State, r: &mut Report) -> BTreeMap<String, u64> {
    let mut out = BTreeMap::new();
    for &seq in state.seqs_of_kind(kinds::BLOB_FORGOTTEN) {
        let payload = match state.payload(seq, &Sha256Digest) {
            Ok(payload) => payload,
            Err(e) => {
                r.problems.push(format!("blobs: {e}"));
                continue;
            }
        };
        match serde_json::from_slice::<Payload>(&payload) {
            Ok(Payload {
                ev: Event::BlobForgotten { hash },
                ..
            }) => {
                out.entry(hash).or_insert(seq);
            }
            _ => r.problems.push(format!(
                "blobs: record seq {seq} is not a readable forget record"
            )),
        }
    }
    out
}

/// Are the bytes of a forgotten hash still in the store? Anything at its
/// path counts, and so does a path that cannot be looked at.
fn check_gone(root: &Path, hash: &str) -> Result<(), String> {
    let Ok(id) = format!("sha256:{hash}").parse::<BlobId>() else {
        return Ok(());
    };
    match fs::symlink_metadata(BlobStore::path_in(root, &id)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!(
            "purge incomplete: forgotten, but its path cannot be read: {e}"
        )),
        Ok(_) => Err("purge incomplete: forgotten, but the bytes are still there".into()),
    }
}

fn check_blobs(data_dir: &Path, state: &State, r: &mut Report) {
    let mut refs = referenced_blobs(state, r);
    let root = data_dir.join("blobs");
    let mut good = 0;
    let mut left_behind = 0;
    for (hash, seq) in forgotten_blobs(state, r) {
        refs.remove(&hash);
        r.forgotten
            .push(format!("sha256:{hash} (record seq {seq})"));
        if let Err(why) = check_gone(&root, &hash) {
            left_behind += 1;
            r.problems
                .push(format!("blobs: sha256:{hash} (record seq {seq}): {why}"));
        }
    }
    for (hash, (seq, size)) in &refs {
        match check_one_blob(&root, hash, *size) {
            Ok(()) => good += 1,
            Err(why) => r
                .problems
                .push(format!("blobs: sha256:{hash} (record seq {seq}): {why}")),
        }
    }
    r.blobs = Some((refs.len() + left_behind, good));
}

fn check_one_blob(root: &Path, hash: &str, size: u64) -> Result<(), String> {
    let id: BlobId = format!("sha256:{hash}")
        .parse()
        .map_err(|_| "the recorded hash is not 64 lowercase hex digits".to_string())?;
    let path = BlobStore::path_in(root, &id);
    let meta = match fs::symlink_metadata(&path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("missing".into()),
        Err(e) => return Err(format!("cannot be read: {e}")),
    };
    if !meta.is_file() {
        return Err("is not a plain file".into());
    }
    if meta.len() != size {
        return Err(format!("has {} bytes, the record says {size}", meta.len()));
    }
    let mut f = fs::File::open(&path).map_err(|e| format!("cannot be read: {e}"))?;
    // The file we hash must be the plain file we just looked at, not
    // something swapped in between (a link, another file): same device and
    // inode on the open descriptor, and still a regular file of that size.
    let fm = f.metadata().map_err(|e| format!("cannot be read: {e}"))?;
    if !fm.is_file() || fm.len() != size || !same_file(&meta, &fm) {
        return Err("changed while being checked".into());
    }
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("cannot be read: {e}"))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    if h.finalize() == id.0 {
        Ok(())
    } else {
        Err("bytes do not match the hash".into())
    }
}

#[cfg(unix)]
fn same_file(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(not(unix))]
fn same_file(_: &fs::Metadata, _: &fs::Metadata) -> bool {
    true
}

fn check_witnesses(state: &State, witnesses: &[Box<dyn Witness>], r: &mut Report) {
    for w in witnesses {
        let name = w.name();
        let out = match w.latest() {
            Err(e) => WitnessOutcome::Problem(format!("cannot be read: {e}")),
            Ok(None) => WitnessOutcome::Empty,
            Ok(Some(h)) => match state.hash_of(h.seq) {
                None => WitnessOutcome::Problem(format!(
                    "holds seq {} but the chain has only {} records (history cut short?)",
                    h.seq,
                    state.len()
                )),
                Some(ours) if *ours != h.hash => WitnessOutcome::Problem(format!(
                    "holds hash {} at seq {}, the chain has {} (history rewritten?)",
                    hex(&h.hash),
                    h.seq,
                    hex(ours)
                )),
                Some(_) => WitnessOutcome::Agrees {
                    seq: h.seq,
                    behind: (state.len() as u64).saturating_sub(h.seq + 1),
                },
            },
        };
        let mut whys = Vec::new();
        if let WitnessOutcome::Problem(why) = &out {
            whys.push(why.clone());
        }
        whys.extend(w.audit(state));
        let out = match (out, whys.first()) {
            (WitnessOutcome::Problem(why), _) => WitnessOutcome::Problem(why),
            (_, Some(first)) => WitnessOutcome::Problem(first.clone()),
            (ok, None) => ok,
        };
        for why in whys {
            r.problems.push(format!("witness {name}: {why}"));
        }
        r.witnesses.push((name, out));
    }
}

/// The command: print the report, return the exit code.
pub fn run(ctx: &Ctx) -> Result<u8, String> {
    let ws = witnesses(&ctx.dirs.data, &ctx.config.sextant.card_key);
    let report = verify(&ctx.dirs.data, &ws);
    print!("{}", report.render());
    Ok(report.exit_code())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::{fill, forget, tmpdir};
    use disc::{Ctx as AppendCtx, Draft, append};
    use serde_json::json;

    /// Synthetic blob record payload, in the shape the items crate writes.
    fn blob_payload(hash: &str, size: u64) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "m": {"rc": 1, "t": 1000, "agent": "test", "session": "s"},
            "e": "blob_recorded", "no": 1, "hash": hash, "size": size, "mime": "text/plain"
        }))
        .unwrap()
    }

    /// Record `bytes` in the chain and store them under their real hash;
    /// returns the hash.
    fn add_blob(dir: &Path, bytes: &[u8]) -> String {
        let hash = BlobId::of(bytes).hex();
        let blobs = BlobStore::open(dir.join("blobs"), 1 << 20, 1 << 30).unwrap();
        blobs.put_bytes(bytes).unwrap();
        drop(blobs);
        record_blob(dir, &hash, bytes.len() as u64);
        hash
    }

    fn record_blob(dir: &Path, hash: &str, size: u64) {
        let mut store = FileStore::open(
            &store_path(dir),
            disc_store_file::SyncPolicy::Always,
            disc_store_file::Recovery::Refuse,
        )
        .unwrap();
        let state = disc::load(&store, &Sha256Digest).unwrap();
        let draft = Draft {
            kind: kinds::BLOB_RECORDED,
            sv: 1,
            stream: 900_000,
            sver: u32::try_from(state.stream_seqs(900_000).len()).unwrap() + 1,
            label: 1,
            credential: false,
            basis: None,
            payload: blob_payload(hash, size),
        };
        let ctx = AppendCtx {
            t_src: 5_000,
            tsrc: 1,
            ceiling: 4,
            rules: [0; 32],
            steps: 1,
            signer: 0,
        };
        let next = append(&state, &[draft], &ctx, &Sha256Digest).unwrap();
        disc::persist(&mut store, &state, &next).unwrap();
    }

    fn blob_path(dir: &Path, hash: &str) -> std::path::PathBuf {
        BlobStore::path_in(
            &dir.join("blobs"),
            &format!("sha256:{hash}").parse().unwrap(),
        )
    }

    struct Fake(Result<Option<WitnessHead>, String>);
    impl Witness for Fake {
        fn name(&self) -> String {
            "fake".into()
        }
        fn latest(&self) -> Result<Option<WitnessHead>, String> {
            self.0.clone()
        }
    }

    fn head_of(dir: &Path) -> WitnessHead {
        let r = verify(dir, &[]);
        let (_, seq, h) = r.chain.unwrap();
        WitnessHead {
            seq: seq.unwrap(),
            hash: h.unwrap(),
        }
    }

    #[test]
    fn a_good_store_passes_with_no_checkpoints_yet() {
        let dir = tmpdir("verify-ok");
        fill(&dir, 3);
        add_blob(&dir, b"synthetic attachment one");
        add_blob(&dir, b"synthetic attachment two");
        let r = verify(&dir, &witnesses(&dir, "sextant-card-key"));
        assert!(r.ok(), "{}", r.render());
        assert_eq!(r.exit_code(), 0);
        assert_eq!(r.blobs, Some((2, 2)));
        let text = r.render();
        assert!(
            text.contains("witness checkpoints: holds no head yet"),
            "{text}"
        );
        assert!(text.contains("result: ok"), "{text}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_empty_store_is_fine_and_a_missing_one_is_not() {
        let dir = tmpdir("verify-empty");
        assert_eq!(verify(&dir, &[]).exit_code(), 1);
        fill(&dir, 0);
        let r = verify(&dir, &[]);
        assert_eq!(r.exit_code(), 0, "{}", r.render());
        assert!(r.render().contains("(empty)"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_altered_old_record_is_caught() {
        let dir = tmpdir("verify-altered");
        fill(&dir, 4);
        let path = store_path(&dir);
        let mut bytes = fs::read(&path).unwrap();
        let at = bytes
            .windows(b"synthetic item 2".len())
            .position(|w| w == b"synthetic item 2")
            .unwrap();
        bytes[at + 15] = b'9'; // "synthetic item 9": same length, different bytes
        fs::write(&path, bytes).unwrap();
        let r = verify(&dir, &[]);
        assert_eq!(r.exit_code(), 1);
        assert!(r.chain.is_none());
        let text = r.render();
        // the store's own frame check trips first on a flipped payload byte
        assert!(text.contains("corrupt frame"), "{text}");
        assert!(text.contains("chain: FAILED"), "{text}");
        assert!(text.contains("result: FAILED"), "{text}");
        assert!(text.contains("blobs: not checked"), "{text}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_torn_tail_is_reported_and_left_alone() {
        use std::io::Write;
        let dir = tmpdir("verify-torn");
        fill(&dir, 2);
        let path = store_path(&dir);
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&[0, 0, 0, 1, 0, 0])
            .unwrap();
        let before = fs::read(&path).unwrap();
        assert_eq!(verify(&dir, &[]).exit_code(), 1);
        assert_eq!(fs::read(&path).unwrap(), before);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_corrupt_resized_and_linked_blobs_are_caught() {
        let dir = tmpdir("verify-blobs");
        fill(&dir, 1);
        let gone = add_blob(&dir, b"synthetic blob that will vanish");
        let flipped = add_blob(&dir, b"synthetic blob that will rot!");
        let short = add_blob(&dir, b"synthetic blob that will shrink");
        let fine = add_blob(&dir, b"synthetic blob left alone");
        let linked = add_blob(&dir, b"synthetic blob replaced by a link");
        // a record whose hash is not even hex
        record_blob(&dir, "not-a-hash", 3);

        fs::remove_file(blob_path(&dir, &gone)).unwrap();
        let p = blob_path(&dir, &flipped);
        let mut b = fs::read(&p).unwrap();
        b[0] ^= 1; // same size, wrong bytes
        fs::remove_file(&p).unwrap(); // stored blobs are read-only
        fs::write(&p, b).unwrap();
        let p = blob_path(&dir, &short);
        let mut b = fs::read(&p).unwrap();
        b.pop();
        fs::remove_file(&p).unwrap(); // stored blobs are read-only
        fs::write(&p, b).unwrap();
        #[cfg(unix)]
        {
            let p = blob_path(&dir, &linked);
            let other = blob_path(&dir, &fine);
            fs::remove_file(&p).unwrap();
            std::os::unix::fs::symlink(other, &p).unwrap();
        }
        let _ = &linked;

        let r = verify(&dir, &[]);
        assert_eq!(r.exit_code(), 1);
        let text = r.render();
        assert!(
            text.contains(&format!("sha256:{gone} (record seq")),
            "{text}"
        );
        assert!(text.contains("missing"), "{text}");
        assert!(text.contains("bytes do not match the hash"), "{text}");
        assert!(text.contains("the record says"), "{text}");
        assert!(text.contains("not 64 lowercase hex"), "{text}");
        #[cfg(unix)]
        assert!(text.contains("not a plain file"), "{text}");
        assert!(!text.contains(&format!("sha256:{fine}")), "{text}");
        // the chain itself is fine
        assert!(text.contains("chain: ok"), "{text}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_forgotten_blob_must_be_gone_and_travels_with_an_export() {
        let dir = tmpdir("verify-forgot");
        fill(&dir, 1);
        let hash = add_blob(&dir, b"synthetic blob to forget");
        add_blob(&dir, b"synthetic blob to keep");
        forget(&dir, &hash, 900_001);
        // a hash nothing ever stored is no problem
        forget(&dir, &"0".repeat(64), 900_002);

        let r = verify(&dir, &[]);
        assert_eq!(r.exit_code(), 1);
        assert_eq!(r.blobs, Some((2, 1)));
        assert!(r.render().contains("purge incomplete"), "{}", r.render());

        fs::remove_file(blob_path(&dir, &hash)).unwrap();
        let r = verify(&dir, &[]);
        assert!(r.ok(), "{}", r.render());
        assert_eq!(r.blobs, Some((1, 1)));

        // export, then import: the record is in the copy, so the missing
        // bytes are still expected there
        let out = tmpdir("verify-forgot-out");
        let file = out.join("copy.fex");
        crate::archive::export(&dir, &file).unwrap();
        let back = out.join("back");
        fs::create_dir_all(&back).unwrap();
        crate::archive::extract(&file, &back).unwrap();
        let r = verify(&back, &[]);
        assert!(r.ok(), "{}", r.render());
        assert_eq!(r.blobs, Some((1, 1)));
        fs::remove_dir_all(&out).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_export_after_a_purge_has_no_bytes_or_previews_of_the_file() {
        let dir = tmpdir("verify-purged");
        fill(&dir, 1);
        let hash = add_blob(&dir, b"synthetic blob to purge");
        let kept = add_blob(&dir, b"synthetic blob that stays");
        forget(&dir, &hash, 900_001);
        let cached = dir.join("previews/deriver-v1/ab");
        fs::create_dir_all(&cached).unwrap();
        fs::write(cached.join("abcd.json"), b"synthetic derived").unwrap();
        let failed =
            flynnos_mcp::blobs::purge_forgotten(&dir.join("blobs"), std::slice::from_ref(&hash));
        assert_eq!(failed, Vec::<String>::new());
        let r = verify(&dir, &[]);
        assert!(r.ok(), "{}", r.render());
        assert!(
            r.render().contains(&format!("forgotten: sha256:{hash}")),
            "{}",
            r.render()
        );
        // a cache made after the purge does not travel either
        fs::create_dir_all(&cached).unwrap();
        fs::write(cached.join("abcd.json"), b"synthetic derived").unwrap();

        let out = tmpdir("verify-purged-out");
        let file = out.join("copy.fex");
        crate::archive::export(&dir, &file).unwrap();
        let back = out.join("back");
        fs::create_dir_all(&back).unwrap();
        crate::archive::extract(&file, &back).unwrap();
        assert!(!back.join("previews").exists());
        assert!(!blob_path(&back, &hash).exists());
        assert!(blob_path(&back, &kept).is_file());
        assert!(verify(&back, &[]).ok());
        fs::remove_dir_all(&out).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn witnesses_agree_lag_or_object() {
        let dir = tmpdir("verify-witness");
        fill(&dir, 3);
        let head = head_of(&dir);
        let w = |r| -> Vec<Box<dyn Witness>> { vec![Box::new(Fake(r))] };

        let r = verify(&dir, &w(Ok(Some(head))));
        assert!(r.ok(), "{}", r.render());
        assert!(r.render().contains("agrees at head seq"));

        // a witness holding an older head is fine
        let old_seq = head.seq - 2;
        let state = disc::load(
            &FileStore::open_read_only(&store_path(&dir)).unwrap(),
            &Sha256Digest,
        )
        .unwrap();
        let old = WitnessHead {
            seq: old_seq,
            hash: *state.hash_of(old_seq).unwrap(),
        };
        let r = verify(&dir, &w(Ok(Some(old))));
        assert!(r.ok(), "{}", r.render());
        assert!(r.render().contains("2 behind"), "{}", r.render());

        // nothing held yet is not a failure
        assert!(verify(&dir, &w(Ok(None))).ok());

        // a different hash at a seq the chain has
        let mut bad = old;
        bad.hash[0] ^= 1;
        let r = verify(&dir, &w(Ok(Some(bad))));
        assert_eq!(r.exit_code(), 1);
        assert!(r.render().contains("history rewritten"), "{}", r.render());

        // ahead of the chain
        let ahead = WitnessHead {
            seq: head.seq + 5,
            hash: head.hash,
        };
        let r = verify(&dir, &w(Ok(Some(ahead))));
        assert_eq!(r.exit_code(), 1);
        assert!(r.render().contains("cut short"), "{}", r.render());

        // unreadable witness
        assert_eq!(verify(&dir, &w(Err("offline".into()))).exit_code(), 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_store_file_verifies_and_is_left_exactly_as_it_was() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmpdir("verify-0444");
        fill(&dir, 3);
        let path = store_path(&dir);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        let before = fs::read(&path).unwrap();
        let meta = fs::metadata(&path).unwrap();
        let r = verify(&dir, &[]);
        assert!(r.ok(), "{}", r.render());
        assert_eq!(fs::read(&path).unwrap(), before);
        let after = fs::metadata(&path).unwrap();
        assert_eq!(after.len(), meta.len());
        assert_eq!(after.modified().unwrap(), meta.modified().unwrap());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_zero_length_store_is_a_failure_and_stays_zero_length() {
        let dir = tmpdir("verify-zero");
        let path = store_path(&dir);
        fs::write(&path, b"").unwrap();
        let mut r = Report::default();
        assert!(replay_with(&dir, &mut r, Duration::from_millis(1)).is_none());
        assert_eq!(verify(&dir, &[]).exit_code(), 1);
        assert_eq!(fs::metadata(&path).unwrap().len(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_tail_that_is_whole_by_the_second_try_passes() {
        use std::io::Write;
        let dir = tmpdir("verify-retry");
        fill(&dir, 2);
        let path = store_path(&dir);
        let good = fs::read(&path).unwrap();
        // a torn tail now, completed (here: removed) while verify waits
        let mut f = fs::OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(&[0, 0, 0, 1, 0, 0]).unwrap();
        drop(f);
        let fixer = {
            let path = path.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(150));
                fs::write(&path, good).unwrap();
            })
        };
        let mut r = Report::default();
        let state = replay_with(&dir, &mut r, Duration::from_millis(300));
        fixer.join().unwrap();
        assert!(state.is_some(), "{:?}", r.problems);
        assert!(r.ok());
        fs::remove_dir_all(&dir).unwrap();
    }
}
